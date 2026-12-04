//! The duplication detector runs of `fallow dupes`, and the audit view of
//! their result.

use fallow_api::audit_run::DuplicationView;
use fallow_config::ResolvedConfig;
use fallow_engine::duplicates::DuplicationAnalysis;

use std::process::ExitCode;

use fallow_engine::change_scope::{ChangeScope, ChangeScopeRequest, PackageBaselineCache};

use super::{DupesOptions, DupesResult, resolve_change_scope};
use crate::error::emit_input_error;

impl DupesResult {
    /// The duplication analysis of this result, as `fallow audit` reads it.
    pub(crate) fn audit_view(&self) -> DuplicationView<'_> {
        DuplicationView {
            clone_groups: self.report.clone_groups.iter().collect(),
            ignored_groups: &self.ignored_clone_groups,
            root: &self.config.root,
            duplication_percentage: self.report.stats.duplication_percentage,
            threshold: self.threshold,
            config: &self.config,
        }
    }
}

/// The exit code of the findings gates of a duplication run.
///
/// `--fail-on-issues` and `--ci` fail on any clone group the report shows.
/// The same builder gives the `gate_outcomes` entry, so the two agree. A
/// stale `code-duplication` marker at `error` fails the
/// `error-severity-findings` gate. The report lists each group and each
/// marker, so no extra line is printed.
pub(super) fn dupes_findings_exit_code(result: &DupesResult) -> u8 {
    let clone_groups_failed = crate::gates::duplication_findings_outcome(
        result.report.stats.clone_groups,
        result.fail_on_issues,
    )
    .is_some_and(|outcome| outcome.fails_run());
    let stale_markers_failed =
        crate::gates::error_severity_count(&result.report.stale_suppressions) > 0;
    crate::exit_codes::gate_failed_exit_code(
        fallow_output::GateName::ErrorSeverityFindings,
        stale_markers_failed,
    )
    .max(crate::exit_codes::gate_failed_exit_code(
        fallow_output::GateName::DuplicationFindings,
        clone_groups_failed,
    ))
}

/// Print a stderr note for the `test` clone groups that `duplicates.tests`
/// hid.
pub(super) fn print_test_minimum_note(stats: &fallow_engine::duplicates::DuplicationStats) {
    let hidden = stats.clone_groups_below_test_minimum;
    if hidden == 0 {
        return;
    }
    let noun = if hidden == 1 { "group" } else { "groups" };
    eprintln!("note: hid {hidden} test clone {noun} below the test minimum");
    eprintln!("  (duplicates.tests.minTokens and duplicates.tests.minLines)");
}

pub(super) fn run_duplication_analysis(
    opts: &DupesOptions<'_>,
    config: &ResolvedConfig,
    files: &[fallow_types::discover::DiscoveredFile],
    dupes_config: &fallow_config::DuplicatesConfig,
    changed_files: Option<&rustc_hash::FxHashSet<std::path::PathBuf>>,
) -> DuplicationAnalysis {
    let cache_dir = (!opts.no_cache).then_some(config.cache_dir.as_path());
    let dupes_config = &fallow_engine::duplicates::with_stale_marker_check(dupes_config, config);
    if let Some(changed_files) = changed_files {
        let changed_files = changed_files.iter().cloned().collect::<Vec<_>>();
        fallow_engine::duplicates::find_duplicates_touching_files_with_defaults(
            &config.root,
            files,
            dupes_config,
            &changed_files,
            cache_dir,
        )
    } else {
        fallow_engine::duplicates::find_duplicates_with_defaults(
            &config.root,
            files,
            dupes_config,
            cache_dir,
        )
    }
}

pub(super) fn run_duplication_analysis_with_session(
    opts: &DupesOptions<'_>,
    session: &fallow_engine::session::AnalysisSession,
    dupes_config: &fallow_config::DuplicatesConfig,
    changed_files: Option<&rustc_hash::FxHashSet<std::path::PathBuf>>,
) -> DuplicationAnalysis {
    let cache_dir = (!opts.no_cache).then_some(session.config().cache_dir.as_path());
    if let Some(changed_files) = changed_files {
        let changed_files = changed_files.iter().cloned().collect::<Vec<_>>();
        session.find_duplicates_touching_files_with_defaults(
            dupes_config,
            &changed_files,
            cache_dir,
        )
    } else {
        session.find_duplicates_with_defaults(dupes_config, cache_dir)
    }
}

/// The diagnostics of a duplication walk, with each `duplicates.ignore` glob
/// that matches no file. A run that reuses the discovery of the dead-code
/// pass takes neither: the dead-code section states them.
pub(super) fn session_workspace_diagnostics(
    session: &fallow_engine::session::AnalysisSession,
) -> Vec<fallow_config::WorkspaceDiagnostic> {
    let mut diagnostics = session.workspace_diagnostics().to_vec();
    diagnostics.extend(
        fallow_engine::ignore_list_notes::duplicates_ignore_diagnostics(
            session.config(),
            session.files(),
        ),
    );
    diagnostics
}

/// The stderr notes of a standalone run: the `--performance` panel and the
/// `duplicates.ignore` globs that match no file.
pub(super) fn print_run_notes(result: &DupesResult, opts: &DupesOptions<'_>) {
    if opts.performance {
        super::print_dupes_performance(result, opts.output);
    }
    crate::report::config_pattern_text::print_section_stderr_notes(
        &result.workspace_diagnostics,
        opts.output,
        opts.quiet,
    );
}

/// Resolve the change scope when the caller discovered the files. The
/// package map needs workspaces only when no earlier analysis of the run
/// resolved it. They come from the resolved run, else from a discovery.
pub(super) fn resolve_change_scope_for_pre_discovered_files(
    opts: &DupesOptions<'_>,
    config: &ResolvedConfig,
    request: ChangeScopeRequest<'_>,
) -> Result<ChangeScope, ExitCode> {
    let resolved_earlier = request.cache.is_some_and(PackageBaselineCache::is_resolved);
    if !request.reads_package_baselines(config) || resolved_earlier {
        return resolve_change_scope(opts, config, request, &[]);
    }
    if let Some(runnable) = opts.run {
        return resolve_change_scope(opts, config, request, runnable.workspaces());
    }
    let (workspaces, _) = fallow_engine::discover::discover_workspace_packages_for_config(
        &config.root,
        &config.ignore_patterns,
        &config.workspace_patterns,
    )
    .map_err(|err| emit_input_error(&format!("Workspace discovery error: {err}"), opts.output))?;
    resolve_change_scope(opts, config, request, &workspaces)
}
