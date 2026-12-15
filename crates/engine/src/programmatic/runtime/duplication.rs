use crate::duplicates::EngineCloneMetadata;
use std::time::Instant;

use crate::{change_scope::ChangeScope, session::AnalysisSession};
use fallow_config::{DuplicatesConfig, PlannedAnalysis};
use fallow_output::{
    DUPES_SCHEMA_VERSION, DupesNextStepsInput, DupesOutput, DupesOutputInput,
    build_dupes_next_steps, build_dupes_output, dupes_meta,
};
use rustc_hash::FxHashSet;

use crate::programmatic::DuplicationOptions;
use crate::programmatic::analysis_context::{
    ProgrammaticAnalysisContext, changed_files_for_run, resolve_programmatic_analysis_context,
    workspace_roots_for_session,
};
use crate::programmatic::next_steps::{
    audit_changed_applicable, setup_pointer_applicable, suggestions_enabled,
};
use crate::programmatic::run::{self, ProgrammaticEntry, ResolvedRun, resolve_programmatic_run};
use fallow_output::dupes_output::{DupesReportPayload, DuplicationGroup};
use fallow_output::runtime_output::DuplicationProgrammaticOutput;

use super::ProgrammaticResult;

/// Run duplication analysis and return typed API output before serialization.
///
/// # Errors
///
/// Returns a structured programmatic error for invalid options, config load
/// failures, or git changed-file failures.
pub fn run_dupes<R: DupesRequest>(request: R) -> R::Output {
    request.execute()
}

/// The result depends on whether the caller needs a report or reusable artifacts.
pub trait DupesRequest {
    /// The report or artifacts requested by the caller.
    type Output;
    /// Run the analysis with the supplied inputs.
    fn execute(self) -> Self::Output;
}

impl DupesRequest for &DuplicationOptions {
    type Output = ProgrammaticResult<DuplicationProgrammaticOutput<EngineCloneMetadata>>;

    fn execute(self) -> Self::Output {
        run_typed_dupes(self)
    }
}

/// Discovery and optional parse data for one duplicate detector pass.
pub enum DupesSource<'a> {
    /// Use the session's duplication production mode.
    Session(&'a AnalysisSession),
    /// Reuse a walk from a compatible dead-code pass.
    Walk {
        /// Settings of the pass that discovered the files.
        config: &'a fallow_config::ResolvedConfig,
        /// Discovered files, before focus filtering.
        files: &'a [fallow_types::discover::DiscoveredFile],
        /// Tokens from the dead-code parse, if available.
        shared_parse: Option<&'a crate::duplicates::SharedParseTokens>,
        /// Optional audit state for a shared parse.
        delta_slot: Option<&'a crate::duplicates::AuditDupeDeltaSlot>,
    },
}

/// Detector settings after configuration and scope resolution.
pub struct PreparedDupes<'a> {
    /// Discovery source for this pass.
    pub source: DupesSource<'a>,
    /// Effective detection options.
    pub config: &'a DuplicatesConfig,
    /// Keep only groups that touch a changed file.
    pub changed_files: Option<&'a FxHashSet<std::path::PathBuf>>,
    /// Optional token cache.
    pub cache_dir: Option<&'a std::path::Path>,
}

impl DupesRequest for PreparedDupes<'_> {
    type Output = crate::duplicates::DuplicationAnalysis;

    fn execute(self) -> Self::Output {
        let changed = self
            .changed_files
            .map(|files| files.iter().cloned().collect::<Vec<_>>());
        let cache = self.cache_dir;
        match self.source {
            DupesSource::Session(session) => match changed {
                Some(files) => {
                    session.find_duplicates_touching_files_with_defaults(self.config, &files, cache)
                }
                None => session.find_duplicates_with_defaults(self.config, cache),
            },
            DupesSource::Walk {
                config,
                files,
                shared_parse,
                delta_slot,
            } => {
                let detector = &crate::duplicates::with_stale_marker_check(self.config, config);
                match (shared_parse, changed.as_deref()) {
                    (Some(tokens), focus) => {
                        crate::duplicates::find_duplicates_sharing_parse_with_delta(
                            &crate::duplicates::SharedParseDuplicationRequest {
                                root: &config.root,
                                files,
                                config: detector,
                                changed_files: focus,
                                cache_dir: cache,
                                shared_parse: tokens,
                                delta_slot,
                            },
                        )
                    }
                    (None, Some(focus)) => {
                        crate::duplicates::find_duplicates_touching_files_with_defaults(
                            &config.root,
                            files,
                            detector,
                            focus,
                            cache,
                        )
                    }
                    (None, None) => crate::duplicates::find_duplicates_with_defaults(
                        &config.root,
                        files,
                        detector,
                        cache,
                    ),
                }
            }
        }
    }
}

/// A report for cross-reference with dead-code findings on an existing walk.
pub struct CrossReferenceDupes<'a> {
    /// The project config of the dead-code pass.
    pub config: &'a fallow_config::ResolvedConfig,
    /// Files retained by that pass.
    pub files: &'a [fallow_types::discover::DiscoveredFile],
}

impl DupesRequest for CrossReferenceDupes<'_> {
    type Output = crate::duplicates::DuplicationReport;
    fn execute(self) -> Self::Output {
        crate::duplicates::find_duplicates(&self.config.root, self.files, &self.config.duplicates)
    }
}

fn run_typed_dupes(
    options: &DuplicationOptions,
) -> ProgrammaticResult<DuplicationProgrammaticOutput<EngineCloneMetadata>> {
    let resolved = resolve_programmatic_analysis_context(&options.analysis)?;
    resolved.install(|| {
        resolved.ensure_not_cancelled("config load and file discovery")?;
        let run = resolve_programmatic_run(&options.analysis, &ProgrammaticEntry::Duplication)?;
        super::config_baselines::load_run_baselines(
            &resolved,
            run.config(),
            super::config_baselines::BaselineLoad {
                readers: super::config_baselines::BaselineReaders {
                    dead_code: false,
                    health: false,
                    dupes: true,
                },
                explicit_dead_code: None,
            },
        )?;
        run_duplication_inner(options, &resolved, &run, true)
    })
}

/// Run duplication analysis in a context and a run that the caller resolved.
/// Audit uses this to hand the change scope of every section to itself.
pub(super) fn run_duplication_in_context(
    options: &DuplicationOptions,
    resolved: &ProgrammaticAnalysisContext,
    run: &ResolvedRun,
) -> ProgrammaticResult<DuplicationProgrammaticOutput<EngineCloneMetadata>> {
    resolved.install(|| run_duplication_inner(options, resolved, run, false))
}

/// With `standalone`, the output also states each `duplicates.ignore` glob
/// that matches no file. In an audit run, the dead-code section states them.
fn run_duplication_inner(
    options: &DuplicationOptions,
    resolved: &ProgrammaticAnalysisContext,
    run: &ResolvedRun,
    standalone: bool,
) -> ProgrammaticResult<DuplicationProgrammaticOutput<EngineCloneMetadata>> {
    let start = Instant::now();
    resolved.ensure_not_cancelled("config load and file discovery")?;
    let session = load_duplication_session(options, resolved, run)?;
    super::dead_code::resolve_package_map_before_analysis(resolved, &session)?;
    let mut result = run_duplication_with_session(options, resolved, &session, None, start)?;
    if standalone {
        result.output.workspace_diagnostics.extend(
            crate::ignore_list_notes::duplicates_ignore_diagnostics(
                session.config(),
                session.files(),
            ),
        );
    }
    Ok(result)
}

pub(super) fn run_duplication_with_session(
    options: &DuplicationOptions,
    resolved: &ProgrammaticAnalysisContext,
    session: &AnalysisSession,
    changed_files: Option<&FxHashSet<std::path::PathBuf>>,
    start: Instant,
) -> ProgrammaticResult<DuplicationProgrammaticOutput<EngineCloneMetadata>> {
    resolved.ensure_not_cancelled("duplication detection")?;
    let dupes_config = build_dupes_config(options, &session.config().duplicates);
    let resolved_changed_files = if changed_files.is_some() {
        None
    } else {
        changed_files_for_run(resolved)?
    };
    let global_files = changed_files.or(resolved_changed_files.as_ref());
    let change_scope =
        resolved.change_scope(global_files, session.config(), session.workspaces())?;
    let cache_dir = (!resolved.no_cache).then_some(session.config().cache_dir.as_path());
    if global_files.is_some() {
        resolved
            .measure_changed_since_scope(session.files().iter().map(|file| file.path.as_path()));
    }
    let analysis = run_dupes(PreparedDupes {
        source: DupesSource::Session(session),
        config: &dupes_config,
        changed_files: global_files,
        cache_dir,
    });

    // Duplication detection cannot fail, so a token set while it ran has to be
    // reported here rather than dressed up as a complete report.
    resolved.ensure_not_cancelled("the duplication report")?;
    run_duplication_report_with_session(
        options,
        resolved,
        session,
        DuplicationRunReport {
            report: analysis.report,
            ignored_clone_groups: analysis.ignored_clone_groups,
            focused_on_changed_files: global_files.is_some(),
        },
        &change_scope,
        start,
    )
}

/// The detector result that one duplication run reports.
pub(super) struct DuplicationRunReport {
    /// The clone groups after every filter.
    pub report: crate::duplicates::DuplicationReport,
    /// The clone groups that `duplicates.ignoredClones` hid.
    pub ignored_clone_groups: Vec<crate::duplicates::IgnoredCloneGroup>,
    /// True when a changed-file set selected the focused detection.
    pub focused_on_changed_files: bool,
}

pub(super) fn run_duplication_report_with_session(
    options: &DuplicationOptions,
    resolved: &ProgrammaticAnalysisContext,
    session: &AnalysisSession,
    run_report: DuplicationRunReport,
    change_scope: &ChangeScope,
    start: Instant,
) -> ProgrammaticResult<DuplicationProgrammaticOutput<EngineCloneMetadata>> {
    let DuplicationRunReport {
        mut report,
        ignored_clone_groups,
        focused_on_changed_files,
    } = run_report;
    // The baseline compares with the whole detector result, before the scope
    // and `top` narrow the report, as in `fallow dupes`.
    let dupes_config = build_dupes_config(options, &session.config().duplicates);
    let baseline_staleness = apply_run_dupes_baseline(
        &mut report,
        resolved,
        session,
        focused_on_changed_files,
        &dupes_config,
    )?;
    let workspace_roots = workspace_roots_for_session(resolved, session.workspaces())?;
    crate::duplicates::apply_scope(
        &mut report,
        &crate::duplicates::DuplicationScope {
            changes: Some(change_scope),
            diff: resolved.diff.as_ref(),
            workspace_roots: workspace_roots.as_ref(),
        },
        session.root(),
    );
    if let Some(top) = options.top {
        crate::duplicates::apply_top(&mut report, top, session.root());
    }

    let root = session.root();
    let payload = DupesReportPayload::<EngineCloneMetadata>::from_report_with_fragments(
        &report,
        options.include_fragments.unwrap_or(true),
    );
    let clone_fingerprints = payload
        .clone_groups
        .iter()
        .map(|group| group.fingerprint.as_str())
        .collect::<Vec<_>>();
    let next_steps = build_dupes_next_steps(DupesNextStepsInput {
        suggestions_enabled: suggestions_enabled(),
        clone_fingerprints: &clone_fingerprints,
        offer_setup: setup_pointer_applicable(root),
        impact_digest: None,
        audit_changed: audit_changed_applicable(root),
        baseline_recheck: None,
    });
    let mut gates = fallow_output::GateOutcomes::new();
    gates.insert_if(
        fallow_output::GateName::DuplicationThreshold,
        fallow_output::duplication_threshold_outcome(
            dupes_config.threshold,
            report.stats.duplication_percentage,
            true,
        ),
    );
    let stale = fallow_output::error_severity_count(&report.stale_suppressions);
    if stale > 0 {
        gates.insert(
            fallow_output::GateName::ErrorSeverityFindings,
            fallow_output::error_severity_outcome(stale, true),
        );
    }
    let mut output: DupesOutput<
        DupesReportPayload<EngineCloneMetadata>,
        DuplicationGroup<EngineCloneMetadata>,
    > = build_dupes_output(DupesOutputInput {
        gate_outcomes: gates.into_option(),
        request_outcomes: resolved.request_outcomes(),
        schema_version: DUPES_SCHEMA_VERSION,
        version: env!("CARGO_PKG_VERSION").to_string(),
        elapsed: start.elapsed(),
        report: payload,
        clone_groups_shown: report.clone_groups_shown(),
        clone_groups_omitted: report.clone_groups_omitted(),
        clone_families_shown: report.clone_families_shown(),
        clone_families_omitted: report.clone_families_omitted(),
        grouped_by: None,
        total_issues: None,
        groups: None,
        baseline_staleness,
        meta: resolved.explain_enabled().then(dupes_meta),
        workspace_diagnostics: session.workspace_diagnostics().to_vec(),
        next_steps,
    });
    output.package_baselines = change_scope.package_baselines();
    Ok(DuplicationProgrammaticOutput {
        output,
        root: session.root().to_path_buf(),
        threshold: dupes_config.threshold,
        ignored_clone_groups,
        telemetry_analysis_run_id: None,
    })
}

/// Hide the clone groups of the duplication baseline of the run, if it has
/// one, and return the `baseline_staleness` object of the envelope.
fn apply_run_dupes_baseline(
    report: &mut crate::duplicates::DuplicationReport,
    resolved: &ProgrammaticAnalysisContext,
    session: &AnalysisSession,
    focused_on_changed_files: bool,
    config: &fallow_config::DuplicatesConfig,
) -> ProgrammaticResult<Option<fallow_output::BaselineStaleness>> {
    use crate::baseline::{BaselineKind, LoadedBaselineFacts};

    let Some(baseline) = resolved.baseline(BaselineKind::Dupes) else {
        return Ok(None);
    };
    let path = &baseline.path;
    let content = crate::saved_file::read_saved_file(session.root(), path).map_err(|err| {
        fallow_output::ProgrammaticError::new(
            format!(
                "failed to read duplication baseline {}: {err}",
                path.display()
            ),
            2,
        )
        .with_code("FALLOW_BASELINE_READ_FAILED")
        .with_context("baseline")
    })?;
    let scope_reasons = crate::baseline::duplication_comparison_scope_reasons(
        session.config(),
        focused_on_changed_files,
    );
    let applied = crate::baseline::apply_duplication_baseline(
        report,
        &content,
        session.root(),
        scope_reasons,
        &crate::baseline::BaselineSettings::dupes(
            config,
            session
                .config()
                .runtime
                .contains(fallow_config::ResolvedConfigFlags::PRODUCTION),
        ),
    )
    .map_err(|position| {
        fallow_output::ProgrammaticError::new(
            format!(
                "failed to apply duplication baseline {}: {position}",
                path.display()
            ),
            2,
        )
        .with_code("FALLOW_BASELINE_INVALID")
        .with_context("baseline")
    })?;
    Ok(Some(applied.staleness.to_loaded_envelope(
        0,
        LoadedBaselineFacts {
            scope_reasons: applied.scope_reasons,
            unrecognised_format: false,
            saved_by: None,
            legacy_keys: false,
            source: Some(baseline.source),
        },
    )))
}

/// Open the duplication session of `run`, with the detector options of
/// `options`.
pub(super) fn load_duplication_session(
    options: &DuplicationOptions,
    resolved: &ProgrammaticAnalysisContext,
    run: &ResolvedRun,
) -> ProgrammaticResult<AnalysisSession> {
    let duplication = run::runnable(run, PlannedAnalysis::Duplication)?;
    let session = duplication.open_session_adjusted(run::SessionAdjustments {
        duplicates: Some(build_dupes_config(
            options,
            &duplication.config().duplicates,
        )),
        ..Default::default()
    });
    Ok(super::dead_code::attach_cancellation(session, resolved))
}

/// The duplication config of a programmatic run: each option over the
/// config, through [`DuplicatesConfig::merged_for_selected_run`].
pub(super) fn build_dupes_config(
    options: &DuplicationOptions,
    config: &DuplicatesConfig,
) -> DuplicatesConfig {
    config.merged_for_selected_run(&fallow_config::DupesInputs {
        mode: options.mode,
        near: options.near,
        min_tokens: options.min_tokens,
        min_lines: options.min_lines,
        min_occurrences: options.min_occurrences,
        threshold: options.threshold,
        skip_local: options.skip_local,
        cross_language: options.cross_language,
        ignore_imports: options.ignore_imports,
        ignore_symlinks: options.ignore_symlinks,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn duplication_options_override_near_and_preserve_reviewed_clones() {
        let config = DuplicatesConfig {
            near: true,
            ignored_clones: vec!["dup:12345678:2".to_string()],
            ..DuplicatesConfig::default()
        };
        let options = DuplicationOptions {
            near: Some(false),
            ..DuplicationOptions::default()
        };

        let merged = build_dupes_config(&options, &config);

        assert!(!merged.near);
        assert_eq!(merged.ignored_clones, config.ignored_clones);
    }
}
