use crate::duplication::EngineCloneMetadata;
use std::time::Instant;

use crate::{change_scope::ChangeScope, session::AnalysisSession};
use fallow_config::{DuplicationConfig, PlannedAnalysis};
use fallow_output::{
    DUPLICATION_SCHEMA_VERSION, DuplicationNextStepsInput, DuplicationOutput,
    DuplicationOutputInput, build_duplication_next_steps, build_duplication_output,
    duplication_meta,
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
use fallow_output::duplication_output::{DuplicationGroup, DuplicationReportPayload};
use fallow_output::runtime_output::DuplicationProgrammaticOutput;

use super::ProgrammaticResult;

/// Run duplication analysis and return typed API output before serialization.
///
/// # Errors
///
/// Returns a structured programmatic error for invalid options, config load
/// failures, or git changed-file failures.
pub fn run_duplication<R: DuplicationRequest>(request: R) -> R::Output {
    request.execute()
}

/// The result depends on whether the caller needs a report or reusable artifacts.
pub trait DuplicationRequest {
    /// The report or artifacts requested by the caller.
    type Output;
    /// Run the analysis with the supplied inputs.
    fn execute(self) -> Self::Output;
}

impl DuplicationRequest for &DuplicationOptions {
    type Output = ProgrammaticResult<DuplicationProgrammaticOutput<EngineCloneMetadata>>;

    fn execute(self) -> Self::Output {
        run_typed_duplication(self)
    }
}

/// Discovery and optional parse data for one duplicate detector pass.
pub enum DuplicationSource<'a> {
    /// Use the session's duplication production mode.
    Session(&'a AnalysisSession),
    /// Reuse a walk from a compatible dead-code pass.
    Walk {
        /// Settings of the pass that discovered the files.
        config: &'a fallow_config::ResolvedConfig,
        /// Discovered files, before focus filtering.
        files: &'a [fallow_types::discover::DiscoveredFile],
        /// Optional symlink facts recorded during discovery.
        symlinks: Option<&'a fallow_types::discover::DiscoveredSymlinks>,
        /// Tokens from the dead-code parse, if available.
        shared_parse: Option<&'a crate::duplication::SharedParseTokens>,
        /// Optional audit state for a shared parse.
        delta_slot: Option<&'a crate::duplication::AuditDupeDeltaSlot>,
    },
}

/// Detector settings after configuration and scope resolution.
pub struct PreparedDuplication<'a> {
    /// Discovery source for this pass.
    pub source: DuplicationSource<'a>,
    /// Effective detection options.
    pub config: &'a DuplicationConfig,
    /// Keep only groups that touch a changed file.
    pub changed_files: Option<&'a FxHashSet<std::path::PathBuf>>,
    /// Optional token cache.
    pub cache_dir: Option<&'a std::path::Path>,
}

impl DuplicationRequest for PreparedDuplication<'_> {
    type Output = crate::duplication::DuplicationAnalysis;

    fn execute(self) -> Self::Output {
        let changed = self
            .changed_files
            .map(|files| files.iter().cloned().collect::<Vec<_>>());
        let cache = self.cache_dir;
        match self.source {
            DuplicationSource::Session(session) => match changed {
                Some(files) => session.find_duplication_touching_files_with_defaults(
                    self.config,
                    &files,
                    cache,
                ),
                None => session.find_duplication_with_defaults(self.config, cache),
            },
            DuplicationSource::Walk {
                config,
                files,
                symlinks,
                shared_parse,
                delta_slot,
            } => {
                let detector = &crate::duplication::with_stale_marker_check(self.config, config);
                match (shared_parse, changed.as_deref()) {
                    (Some(tokens), focus) => {
                        crate::duplication::find_duplication_sharing_parse_with_delta(
                            &crate::duplication::SharedParseDuplicationRequest {
                                root: &config.root,
                                files,
                                discovered_symlinks: symlinks,
                                config: detector,
                                changed_files: focus,
                                cache_dir: cache,
                                shared_parse: tokens,
                                delta_slot,
                            },
                        )
                    }
                    (None, Some(focus)) => {
                        crate::duplication::find_duplication_touching_files_with_defaults(
                            &config.root,
                            files,
                            symlinks,
                            detector,
                            focus,
                            cache,
                        )
                    }
                    (None, None) => {
                        crate::duplication::find_duplication_with_defaults_and_symlinks(
                            &config.root,
                            files,
                            symlinks,
                            detector,
                            cache,
                        )
                    }
                }
            }
        }
    }
}

/// A report for cross-reference with dead-code findings on an existing walk.
pub struct CrossReferenceDuplication<'a> {
    /// The project config of the dead-code pass.
    pub config: &'a fallow_config::ResolvedConfig,
    /// Files retained by that pass.
    pub files: &'a [fallow_types::discover::DiscoveredFile],
}

impl DuplicationRequest for CrossReferenceDuplication<'_> {
    type Output = crate::duplication::DuplicationReport;
    fn execute(self) -> Self::Output {
        crate::duplication::find_duplication(
            &self.config.root,
            self.files,
            &self.config.duplication,
        )
    }
}

fn run_typed_duplication(
    options: &DuplicationOptions,
) -> ProgrammaticResult<DuplicationProgrammaticOutput<EngineCloneMetadata>> {
    crate::programmatic::validate_duplication_threshold(options.threshold)?;
    if options.top.is_some() && options.analysis.gates.group_by.is_some() {
        return Err(fallow_output::ProgrammaticError::new(
            "--top and --group-by cannot be combined on duplication",
            2,
        ));
    }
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
                    duplication: true,
                },
                explicit_dead_code: None,
            },
        )?;
        run_duplication_inner(options, &resolved, &run)
    })
}

/// Run duplication analysis in a context and a run that the caller resolved.
/// Audit uses this to hand the change scope of every section to itself.
pub(super) fn run_duplication_in_context(
    options: &DuplicationOptions,
    resolved: &ProgrammaticAnalysisContext,
    run: &ResolvedRun,
) -> ProgrammaticResult<DuplicationProgrammaticOutput<EngineCloneMetadata>> {
    resolved.install(|| run_duplication_inner(options, resolved, run))
}

/// Run duplication on its own session. The output also states each
/// `duplication.ignore` glob that matches no file, because an audit or a
/// combined run can have no dead-code section that states them (issue #7028).
fn run_duplication_inner(
    options: &DuplicationOptions,
    resolved: &ProgrammaticAnalysisContext,
    run: &ResolvedRun,
) -> ProgrammaticResult<DuplicationProgrammaticOutput<EngineCloneMetadata>> {
    let start = Instant::now();
    resolved.ensure_not_cancelled("config load and file discovery")?;
    let session = load_duplication_session(options, resolved, run)?;
    super::dead_code::resolve_package_map_before_analysis(resolved, &session)?;
    let mut result =
        run_duplication_with_session(options, resolved, &session, run.command(), start)?;
    result.output.workspace_diagnostics.extend(
        crate::ignore_list_notes::duplication_ignore_diagnostics(session.config(), session.files()),
    );
    Ok(result)
}

pub(super) fn run_duplication_with_session(
    options: &DuplicationOptions,
    resolved: &ProgrammaticAnalysisContext,
    session: &AnalysisSession,
    command: fallow_config::CommandKind,
    start: Instant,
) -> ProgrammaticResult<DuplicationProgrammaticOutput<EngineCloneMetadata>> {
    resolved.ensure_not_cancelled("duplication detection")?;
    let duplication_config = build_duplication_config(options, &session.config().duplication)?;
    let changed_files = changed_files_for_run(resolved)?;
    let global_files = changed_files.as_ref();
    let change_scope =
        resolved.change_scope(global_files, session.config(), session.workspaces())?;
    let cache_dir = (!resolved.no_cache()).then_some(session.config().cache_dir.as_path());
    if global_files.is_some() {
        resolved
            .measure_changed_since_scope(session.files().iter().map(|file| file.path.as_path()));
    }
    let analysis = run_duplication(PreparedDuplication {
        source: DuplicationSource::Session(session),
        config: &duplication_config,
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
            command,
            report: analysis.report,
            ignored_clone_groups: analysis.ignored_clone_groups,
            default_ignore_skips: analysis.default_ignore_skips,
            focused_on_changed_files: global_files.is_some(),
            source_problems: Some(analysis.source_problems),
        },
        &change_scope,
        start,
    )
}

/// The detector result that one duplication run reports.
pub(super) struct DuplicationRunReport {
    /// Audit applies its own rule to the detected groups.
    pub command: fallow_config::CommandKind,
    /// The clone groups before the rule and baseline filters.
    pub report: crate::duplication::DuplicationReport,
    /// The clone groups that `duplication.ignoredClones` hid.
    pub ignored_clone_groups: Vec<crate::duplication::IgnoredCloneGroup>,
    /// Files that matched each default ignore pattern.
    pub default_ignore_skips: crate::duplication::DefaultIgnoreSkips,
    /// True when a changed-file set selected the focused detection.
    pub focused_on_changed_files: bool,
    /// Files that the run could not read or fully parse. `None` when the
    /// dead-code section of the same run states them. That section then also
    /// holds the `parse-error` gate.
    pub source_problems: Option<crate::results::DuplicationSourceProblems>,
}

pub(super) fn run_duplication_report_with_session(
    options: &DuplicationOptions,
    resolved: &ProgrammaticAnalysisContext,
    session: &AnalysisSession,
    run_report: DuplicationRunReport,
    change_scope: &ChangeScope,
    start: Instant,
) -> ProgrammaticResult<DuplicationProgrammaticOutput<EngineCloneMetadata>> {
    let mut report = run_report.report;
    // Compare all detected groups before severity, scope and display filters.
    let duplication_config = build_duplication_config(options, &session.config().duplication)?;
    let baseline_staleness = apply_run_duplication_baseline(
        &mut report,
        resolved,
        session,
        run_report.focused_on_changed_files,
        &duplication_config,
    )?;
    crate::duplication::apply_clone_severities(&mut report, session.config(), run_report.command);
    let workspace_roots = workspace_roots_for_session(resolved, session)?;
    crate::duplication::apply_scope(
        &mut report,
        &crate::duplication::DuplicationScope {
            changes: Some(change_scope),
            diff: resolved.diff.as_ref(),
            workspace_roots: workspace_roots.as_ref(),
        },
        session.root(),
    );
    let mut workspace_diagnostics = duplication_diagnostics(session, options);
    let parse_error = run_report.source_problems.and_then(|problems| {
        workspace_diagnostics.extend(problems.report(session.config()));
        super::gates::parse_error_outcome(
            session.config().fail_on_parse_error(),
            true,
            &super::gates::parse_degraded_files(session.root(), &workspace_diagnostics),
        )
    });
    let clones = crate::duplication::measure_clones(
        &mut report,
        session.config(),
        crate::duplication::CloneGatePolicy {
            command: run_report.command,
            selected: options.selection.selected(),
            threshold: duplication_config.threshold,
            promote: options.analysis.gates.fail_on_findings,
        },
        &mut workspace_diagnostics,
    );
    if let Some(top) = options.top {
        crate::duplication::apply_top(&mut report, top, session.root());
    }

    let settings = &options.analysis.gates;
    let root = session.root();
    let groups = duplication_groups(options, session, &report)?;
    let payload = DuplicationReportPayload::<EngineCloneMetadata>::from_report_with_fragments(
        &report,
        options.include_fragments.unwrap_or(true),
    );
    let next_steps = duplication_next_steps(root, &payload);
    let gates = super::gates::duplication_gate_outcomes(
        &super::gates::DuplicationGateInputs {
            clones,
            baseline_staleness: baseline_staleness.as_ref(),
            fail_on_stale_baseline: settings.fail_on_stale_baseline,
            marker_errors: report.marker_errors(),
            parse_error,
        },
        None,
        settings.report_only,
    )
    .map(|gates| super::gates::apply_findings_gate(gates, settings.findings_gate));
    let mut output: DuplicationOutput<
        DuplicationReportPayload<EngineCloneMetadata>,
        DuplicationGroup<EngineCloneMetadata>,
    > = build_duplication_output(DuplicationOutputInput {
        gate_outcomes: gates,
        request_outcomes: resolved.request_outcomes(),
        schema_version: DUPLICATION_SCHEMA_VERSION,
        version: env!("CARGO_PKG_VERSION").to_string(),
        elapsed: start.elapsed(),
        report: payload,
        clone_groups_shown: report.clone_groups_shown(),
        clone_groups_omitted: report.clone_groups_omitted(),
        clone_families_shown: report.clone_families_shown(),
        clone_families_omitted: report.clone_families_omitted(),
        grouped_by: settings.group_by,
        total_findings: groups.as_ref().map(|_| report.clone_groups.len()),
        groups,
        baseline_staleness,
        meta: resolved.explain_enabled().then(duplication_meta),
        workspace_diagnostics,
        next_steps,
    });
    output.package_baselines = change_scope.package_baselines();
    Ok(DuplicationProgrammaticOutput {
        exit_code: super::gates::status_with_baseline(
            output.gate_outcomes.as_ref(),
            baseline_staleness.as_ref(),
            settings.fail_on_stale_baseline,
        ),
        default_ignore_skips: (settings.explain_skipped == super::gates::SkippedFiles::Explain)
            .then_some(run_report.default_ignore_skips),
        output,
        root: session.root().to_path_buf(),
        threshold: duplication_config.threshold,
        ignored_clone_groups: run_report.ignored_clone_groups,
        telemetry_analysis_run_id: None,
    })
}

fn duplication_next_steps(
    root: &std::path::Path,
    payload: &DuplicationReportPayload<EngineCloneMetadata>,
) -> Vec<fallow_types::output::NextStep> {
    let clone_fingerprints = payload
        .clone_groups
        .iter()
        .map(|group| group.fingerprint.as_str())
        .collect::<Vec<_>>();
    build_duplication_next_steps(DuplicationNextStepsInput {
        suggestions_enabled: suggestions_enabled(),
        clone_fingerprints: &clone_fingerprints,
        offer_setup: setup_pointer_applicable(root),
        impact_digest: None,
        audit_changed: audit_changed_applicable(root),
        baseline_recheck: None,
    })
}

fn duplication_diagnostics(
    session: &AnalysisSession,
    options: &DuplicationOptions,
) -> Vec<fallow_config::WorkspaceDiagnostic> {
    let mut diagnostics = session.workspace_diagnostics().to_vec();
    let requested = options.selection.explicit();
    if !requested.is_empty() {
        let surface = fallow_types::rules::RuleSurface::Duplication;
        diagnostics.extend(crate::requested_rule_off::requested_rule_off_diagnostics(
            session.config(),
            requested.intersection(surface.rules()),
            crate::requested_rule_off::requested_rules_run_by_overrides(
                session.config(),
                session.files(),
                requested,
                surface,
            ),
            false,
        ));
    }
    diagnostics
}

/// Hide the clone groups of the duplication baseline of the run, if it has
/// one, and return the `baseline_staleness` object of the envelope.
fn apply_run_duplication_baseline(
    report: &mut crate::duplication::DuplicationReport,
    resolved: &ProgrammaticAnalysisContext,
    session: &AnalysisSession,
    focused_on_changed_files: bool,
    config: &fallow_config::DuplicationConfig,
) -> ProgrammaticResult<Option<fallow_output::BaselineStaleness>> {
    use crate::baseline::BaselineKind;

    let Some(baseline) = resolved.baseline(BaselineKind::Duplication) else {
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
        &crate::baseline::BaselineSettings::duplication(config, session.config().production()),
    )
    .map_err(|position| {
        fallow_output::ProgrammaticError::new(
            format!(
                "failed to apply duplication baseline {}: {}",
                path.display(),
                crate::baseline::BaselineFile::with_migration_path(
                    &position,
                    path,
                    session.root(),
                    resolved.config_path().as_deref(),
                )
            ),
            2,
        )
        .with_code("FALLOW_BASELINE_INVALID")
        .with_context("baseline")
    })?;
    Ok(Some(applied.staleness.to_envelope(
        0,
        applied.scope_reasons,
        Some(baseline.source),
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
        duplication: Some(build_duplication_config(
            options,
            &duplication.config().duplication,
        )?),
        ..Default::default()
    });
    Ok(super::dead_code::attach_cancellation(session, resolved))
}

/// The duplication config of a programmatic run: each option over the
/// config, through [`DuplicationConfig::merged_for_selected_run`].
pub(super) fn build_duplication_config(
    options: &DuplicationOptions,
    config: &DuplicationConfig,
) -> ProgrammaticResult<DuplicationConfig> {
    let threshold = crate::programmatic::validate_duplication_threshold(options.threshold)?;
    Ok(
        config.merged_for_selected_run(&fallow_config::DuplicationInputs {
            mode: options.mode,
            near: options.near,
            min_tokens: options.min_tokens,
            min_lines: options.min_lines,
            min_occurrences: options.min_occurrences,
            threshold,
            skip_local: options.skip_local,
            cross_language: options.cross_language,
            ignore_imports: options.ignore_imports,
            ignore_symlinks: options.ignore_symlinks,
            test_profile: options.test_profile,
        }),
    )
}

fn duplication_groups(
    options: &DuplicationOptions,
    session: &AnalysisSession,
    report: &crate::duplication::DuplicationReport,
) -> ProgrammaticResult<Option<Vec<DuplicationGroup<EngineCloneMetadata>>>> {
    let root = session.root();
    options
        .analysis
        .gates
        .group_by
        .map(|mode| {
            let resolver = super::gates::grouping::for_config(mode, session.config())?;
            let mut grouping =
                super::gates::grouping::build_duplication_grouping(report, root, &resolver);
            if options.include_fragments == Some(false) {
                for group in &mut grouping.groups {
                    group.strip_fragments();
                }
            }
            Ok::<_, fallow_output::ProgrammaticError>(grouping.groups)
        })
        .transpose()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typed_threshold_enforces_the_measured_percentage() {
        let project = tempfile::tempdir().expect("project");
        for name in ["a.ts", "b.ts"] {
            std::fs::write(
                project.path().join(name),
                "export function repeated() {\n  return ['a', 'b', 'c'].join(',');\n}\n",
            )
            .expect("clone");
        }
        let settings = crate::baseline::BaselineSettings::duplication(
            &DuplicationConfig {
                min_tokens: 1,
                min_lines: 1,
                threshold: Some(1.0),
                ..Default::default()
            },
            false,
        );
        let baseline = serde_json::json!({"version":4,"duplication":{"settings":settings,"normalized_clone_fingerprints":[]}});
        std::fs::write(
            project.path().join("duplication.json"),
            baseline.to_string(),
        )
        .expect("baseline");
        std::fs::write(
            project.path().join(".fallowrc.json"),
            r#"{"baselines":{"duplication":"duplication.json"}}"#,
        )
        .expect("config");
        let options = DuplicationOptions {
            analysis: crate::programmatic::AnalysisOptions {
                root: Some(project.path().to_owned()),
                ..Default::default()
            },
            min_tokens: Some(1),
            min_lines: Some(1),
            threshold: Some(1.0),
            ..Default::default()
        };
        let report = crate::programmatic::serialize_duplication_programmatic_json(
            run_duplication(&options).expect("analysis"),
        )
        .expect("report");
        let gate = &report["gate_outcomes"]["duplication-threshold"];
        assert_eq!(gate["status"], "fail", "{report}");
        assert_eq!(gate["threshold"], 1.0);
        assert_eq!(gate["enforced"], true);
        assert_eq!(report["exit_code"], 1);
        assert!(report["baseline_staleness"].is_object());
        assert_eq!(
            report["gate_outcomes"]["stale-baseline"]["status"], "pass",
            "{report}"
        );
    }

    #[test]
    fn duplication_options_override_near_and_preserve_reviewed_clones() {
        let config = DuplicationConfig {
            near: true,
            ignored_clones: vec!["dup:12345678:2".to_string()],
            ..DuplicationConfig::default()
        };
        let options = DuplicationOptions {
            near: Some(false),
            ..DuplicationOptions::default()
        };

        let merged = build_duplication_config(&options, &config).expect("valid config");

        assert!(!merged.near);
        assert_eq!(merged.ignored_clones, config.ignored_clones);
    }

    #[test]
    fn programmatic_duplication_rejects_invalid_threshold_and_normalizes_neg_zero() {
        let project = tempfile::tempdir().expect("project");
        std::fs::write(
            project.path().join("a.ts"),
            "export function ok() { return 1; }\n",
        )
        .expect("write");

        for invalid in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, -1.0, 101.0] {
            let options = DuplicationOptions {
                analysis: crate::programmatic::AnalysisOptions {
                    root: Some(project.path().to_owned()),
                    ..Default::default()
                },
                threshold: Some(invalid),
                ..Default::default()
            };
            let err =
                run_duplication(&options).expect_err(&format!("threshold {invalid:?} must fail"));
            assert_eq!(err.exit_code, 2, "threshold {invalid:?}: {err:?}");

            let combined = crate::programmatic::CombinedOptions {
                analysis: crate::programmatic::AnalysisOptions {
                    root: Some(project.path().to_owned()),
                    ..Default::default()
                },
                duplication_options: DuplicationOptions {
                    threshold: Some(invalid),
                    ..Default::default()
                },
                ..Default::default()
            };
            let combined_err = crate::programmatic::run_combined(&combined)
                .expect_err(&format!("combined threshold {invalid:?} must fail"));
            assert_eq!(
                combined_err.exit_code, 2,
                "combined threshold {invalid:?}: {combined_err:?}"
            );

            let trace = crate::programmatic::TraceCloneOptions {
                duplication: DuplicationOptions {
                    analysis: crate::programmatic::AnalysisOptions {
                        root: Some(project.path().to_owned()),
                        ..Default::default()
                    },
                    threshold: Some(invalid),
                    ..Default::default()
                },
                target: crate::programmatic::TraceCloneTarget::Location {
                    file: "a.ts".to_owned(),
                    line: 1,
                },
            };
            let trace_err = crate::programmatic::run_trace_clone(&trace)
                .expect_err(&format!("trace_clone threshold {invalid:?} must fail"));
            assert_eq!(
                trace_err.exit_code, 2,
                "trace_clone threshold {invalid:?}: {trace_err:?}"
            );
        }

        for valid in [0.0, -0.0, 100.0] {
            let options = DuplicationOptions {
                analysis: crate::programmatic::AnalysisOptions {
                    root: Some(project.path().to_owned()),
                    ..Default::default()
                },
                threshold: Some(valid),
                ..Default::default()
            };
            let output = run_duplication(&options)
                .unwrap_or_else(|err| panic!("threshold {valid:?} must succeed: {err:?}"));
            let gate = output
                .output
                .gate_outcomes
                .as_ref()
                .expect("gate outcomes")
                .get(&fallow_output::GateName::DuplicationThreshold)
                .expect("duplication-threshold gate");
            let expected = if valid == 0.0 { 0.0 } else { valid };
            assert_eq!(gate.threshold, Some(expected));
            if valid == 0.0 {
                assert!(
                    !gate.threshold.unwrap().is_sign_negative(),
                    "-0.0 must normalize to 0.0"
                );
            }
        }
    }
}
