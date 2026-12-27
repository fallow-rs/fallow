//! Health analysis data preparation.

use crate::health::file_scores::FileScoresAndChurnInputFlags;
use fallow_config::ResolvedConfig;

use crate::results::DeadCodeAnalysisArtifacts;

use super::framework_health::FrameworkHealthFacts;
use super::test_reach::SharedTestReach;
use super::{
    FileScoresAndChurnInput, HealthError, HealthOptions, HealthSeams,
    runtime_inventory::{RuntimeInventoryInput, build_runtime_request},
};
use super::{compute_file_scores_and_churn, hotspots, print_slow_churn_note, scoring};

pub(super) struct HealthAnalysisData {
    pub(super) runtime_coverage: Option<fallow_output::RuntimeCoverageReport>,
    pub(super) score_output: Option<scoring::FileScoreOutput>,
    pub(super) files_scored: Option<usize>,
    pub(super) average_maintainability: Option<f64>,
    pub(super) framework_health_facts: Option<FrameworkHealthFacts>,
    pub(super) coverage_ms: f64,
    pub(super) file_scores_ms: f64,
    pub(super) git_churn_ms: f64,
    pub(super) git_churn_cache_hit: bool,
    pub(super) git_log_bytes: u64,
    pub(super) churn_fetch: Option<hotspots::ChurnFetchResult>,
}

fallow_types::flag_set! {
    /// Flags for [`HealthAnalysisDataInput`].
    pub(super) struct HealthAnalysisDataInputFlags {
        NEEDS_FILE_SCORES,
        ENFORCE_CRAP,
        CHANGED_CRAP_ONLY,
        /// Compute the mocked seams: the run reports coverage gaps.
        MOCKED_SEAMS,
    }
}

pub(super) struct HealthAnalysisDataInput<'a> {
    pub(super) opts: &'a HealthOptions<'a>,
    pub(super) config: &'a ResolvedConfig,
    pub(super) workspaces: &'a [fallow_config::WorkspaceInfo],
    pub(super) modules: &'a [crate::source::ModuleInfo],
    pub(super) file_paths:
        &'a rustc_hash::FxHashMap<crate::discover::FileId, &'a std::path::PathBuf>,
    pub(super) ignore_set: &'a globset::GlobSet,
    pub(super) changed_files: Option<&'a rustc_hash::FxHashSet<std::path::PathBuf>>,
    pub(super) ws_roots: Option<&'a crate::workspace_scope::WorkspaceScope>,
    pub(super) istanbul_coverage: Option<&'a scoring::IstanbulCoverage>,
    pub(super) coverage_ms: f64,
    pub(super) pre_computed_analysis: Option<DeadCodeAnalysisArtifacts>,
    pub(super) flags: HealthAnalysisDataInputFlags,
    pub(super) seams: &'a HealthSeams<'a>,
    pub(super) threshold_resolver: &'a super::threshold_overrides::ThresholdOverrideResolver,
}

pub(super) fn prepare_health_analysis_data(
    input: HealthAnalysisDataInput<'_>,
) -> Result<HealthAnalysisData, HealthError> {
    let mut input = input;
    let needs_analysis_output = input
        .flags
        .contains(HealthAnalysisDataInputFlags::NEEDS_FILE_SCORES)
        || input.opts.runtime_coverage.is_some();
    let seams = input.seams;
    let mut shared_analysis =
        prepare_shared_health_analysis(&mut input, needs_analysis_output, seams)?;
    // File scoring and the runtime coverage seam share one full-project graph.
    let test_reach = SharedTestReach::new(input.config, input.workspaces, input.file_paths);

    let framework_health_facts = shared_analysis.framework_health_facts.take();
    let runtime_coverage_scope = RuntimeCoverageAnalysisScope {
        opts: input.opts,
        config: input.config,
        modules: input.modules,
        shared_analysis_output: None,
        istanbul_coverage: input.istanbul_coverage,
        file_paths: input.file_paths,
        ignore_set: input.ignore_set,
        changed_files: input.changed_files,
        ws_roots: input.ws_roots,
        test_reach: &test_reach,
    };
    let needs_file_scores = input
        .flags
        .contains(HealthAnalysisDataInputFlags::NEEDS_FILE_SCORES);

    let ((file_score_result, file_scores_ms, churn_fetch), runtime_coverage) =
        compute_file_scores_and_churn(
            FileScoresAndChurnInput {
                opts: input.opts,
                config: input.config,
                modules: input.modules,
                file_paths: input.file_paths,
                changed_files: input.changed_files,
                ws_roots: input.ws_roots,
                ignore_set: input.ignore_set,
                istanbul_coverage: input.istanbul_coverage,
                flags: fallow_types::flag_set!(FileScoresAndChurnInputFlags {
                    NEEDS_FILE_SCORES: input
                        .flags
                        .contains(HealthAnalysisDataInputFlags::NEEDS_FILE_SCORES),
                    ENFORCE_CRAP: input
                        .flags
                        .contains(HealthAnalysisDataInputFlags::ENFORCE_CRAP),
                    CHANGED_CRAP_ONLY: input
                        .flags
                        .contains(HealthAnalysisDataInputFlags::CHANGED_CRAP_ONLY),
                    MOCKED_SEAMS: input
                        .flags
                        .contains(HealthAnalysisDataInputFlags::MOCKED_SEAMS),
                }),
                threshold_resolver: input.threshold_resolver,
                test_reach: &test_reach,
            },
            || {
                let runtime_coverage = analyze_runtime_coverage(
                    RuntimeCoverageAnalysisScope {
                        shared_analysis_output: shared_analysis.output.as_ref(),
                        ..runtime_coverage_scope
                    },
                    seams,
                )?;
                let precomputed = shared_analysis.take_for_file_scores(needs_file_scores);
                Ok((runtime_coverage, precomputed))
            },
        )?;
    let (git_churn_ms, git_churn_cache_hit) = churn_fetch
        .as_ref()
        .map_or((0.0, false), |cf| (cf.git_log_ms, cf.cache_hit));
    let git_log_bytes = churn_fetch.as_ref().map_or(0, |cf| cf.result.git_log_bytes);
    let (score_output, files_scored, average_maintainability) = file_score_result;

    print_slow_churn_note(input.opts, churn_fetch.as_ref());

    Ok(HealthAnalysisData {
        runtime_coverage,
        score_output,
        files_scored,
        average_maintainability,
        framework_health_facts,
        coverage_ms: input.coverage_ms,
        file_scores_ms,
        git_churn_ms,
        git_churn_cache_hit,
        git_log_bytes,
        churn_fetch,
    })
}

fn prepare_shared_analysis_output(
    config: &ResolvedConfig,
    modules: &[crate::source::ModuleInfo],
    pre_computed: Option<DeadCodeAnalysisArtifacts>,
    needed: bool,
) -> Result<Option<DeadCodeAnalysisArtifacts>, HealthError> {
    if !needed {
        return Ok(None);
    }
    let mut artifacts = match pre_computed {
        Some(pre) => pre,
        None => crate::dead_code::analyze_with_parse_result(config, modules).map_err(|e| {
            HealthError::with_optional_code(
                format!("analysis failed: {e}"),
                2,
                e.code().map(str::to_owned),
            )
        })?,
    };
    // The caller can pass results that a rule pass filtered for a report. The
    // vital signs and file scores measure the code, so they count the findings
    // that the cascade filter hid.
    artifacts.results.restore_cascade_findings();
    // The detector runs for the whole project when only an override enables
    // `prop-drilling`. Drop the chains whose source file resolves to `off`.
    crate::effective_severity::apply_prop_drilling_severities(&mut artifacts.results, config);
    Ok(Some(artifacts))
}

#[derive(Clone, Copy)]
struct RuntimeCoverageAnalysisScope<'a> {
    opts: &'a HealthOptions<'a>,
    config: &'a ResolvedConfig,
    modules: &'a [crate::source::ModuleInfo],
    shared_analysis_output: Option<&'a DeadCodeAnalysisArtifacts>,
    istanbul_coverage: Option<&'a scoring::IstanbulCoverage>,
    file_paths: &'a rustc_hash::FxHashMap<crate::discover::FileId, &'a std::path::PathBuf>,
    ignore_set: &'a globset::GlobSet,
    changed_files: Option<&'a rustc_hash::FxHashSet<std::path::PathBuf>>,
    ws_roots: Option<&'a crate::workspace_scope::WorkspaceScope>,
    test_reach: &'a SharedTestReach<'a>,
}

fn analyze_runtime_coverage(
    input: RuntimeCoverageAnalysisScope<'_>,
    seams: &HealthSeams<'_>,
) -> Result<Option<fallow_output::RuntimeCoverageReport>, HealthError> {
    let Some(production_options) = input.opts.runtime_coverage.as_ref() else {
        return Ok(None);
    };
    let Some(analysis_output) = input.shared_analysis_output else {
        return Err(HealthError::message(
            "runtime coverage requires analysis output",
            2,
        ));
    };
    let provider = seams
        .runtime_coverage_provider
        .ok_or_else(|| HealthError::message("runtime coverage provider is unavailable", 2))?;
    let request = build_runtime_request(
        production_options,
        &RuntimeInventoryInput {
            root: &input.config.root,
            modules: input.modules,
            analysis_output,
            istanbul_coverage: input.istanbul_coverage,
            file_paths: input.file_paths,
            ignore_set: input.ignore_set,
            changed_files: input.changed_files,
            ws_roots: input.ws_roots,
            top: input.opts.top,
            codeowners: crate::codeowners::CodeOwnersPath::of(input.config),
            quiet: input
                .opts
                .flags
                .contains(crate::health::HealthExecutionFlags::QUIET),
            test_reach: input.test_reach.get(),
        },
    )
    .map_err(|message| HealthError::message(message, 2))?;
    provider
        .analyze(&request)
        .map(Some)
        .map_err(|err| HealthError::with_optional_code(err.message, err.exit_code, err.code))
}

struct PreparedSharedHealthAnalysis {
    output: Option<DeadCodeAnalysisArtifacts>,
    framework_health_facts: Option<FrameworkHealthFacts>,
}

impl PreparedSharedHealthAnalysis {
    fn take_for_file_scores(
        &mut self,
        needs_file_scores: bool,
    ) -> Option<DeadCodeAnalysisArtifacts> {
        if needs_file_scores {
            self.output.take()
        } else {
            None
        }
    }
}

fn prepare_shared_health_analysis(
    input: &mut HealthAnalysisDataInput<'_>,
    needs_analysis_output: bool,
    seams: &HealthSeams<'_>,
) -> Result<PreparedSharedHealthAnalysis, HealthError> {
    let output = prepare_shared_analysis_output(
        input.config,
        input.modules,
        input.pre_computed_analysis.take(),
        needs_analysis_output,
    )?;
    let framework_health_facts = output.as_ref().map(|output| FrameworkHealthFacts {
        unused_load_data_keys_global_abstain: output.results.unused_load_data_keys_global_abstain,
    });
    if let Some(graph) = output.as_ref().and_then(|output| output.graph.as_ref()) {
        (seams.note_graph_structure)(graph.module_count(), graph.edge_count());
    }

    Ok(PreparedSharedHealthAnalysis {
        output,
        framework_health_facts,
    })
}
