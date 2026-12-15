//! The duplication detector runs of `fallow dupes`, and the audit view of
//! their result.

use fallow_api::audit_run::DuplicationView;
use fallow_config::ResolvedConfig;
use fallow_engine::duplicates::{AuditDupeDeltaSlot, DuplicationAnalysis, SharedParseTokens};

use std::process::ExitCode;

use fallow_engine::change_scope::{ChangeScope, ChangeScopeRequest, PackageBaselineCache};

use super::{DupesOptions, DupesResult, resolve_change_scope};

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

/// The files of a duplication run that an earlier analysis of the run
/// walked, with the tokens that its parse gave.
pub(super) struct PreDiscoveredFiles<'a> {
    pub(super) files: Vec<fallow_types::discover::DiscoveredFile>,
    pub(super) shared_parse: Option<&'a SharedParseTokens>,
    pub(super) delta_slot: Option<&'a AuditDupeDeltaSlot>,
}

/// Run duplication analysis using a pre-discovered file list (e.g. from the dead-code
/// pipeline). Skips re-running `discover_files`, mirroring the audit/combined-mode path
/// that already shares parsed modules with health.
pub fn execute_dupes_with_files(
    opts: &DupesOptions<'_>,
    files: Vec<fallow_types::discover::DiscoveredFile>,
) -> Result<DupesResult, ExitCode> {
    let pre = PreDiscoveredFiles {
        files,
        shared_parse: None,
        delta_slot: None,
    };
    super::execute_dupes_inner(opts, Some(pre))
}

/// [`execute_dupes_with_files`] that takes the tokens of each file from
/// `shared_parse` when the token cache has no entry for it, and optionally
/// captures the tokenized corpus into `delta_slot` for an in-memory audit base
/// pass. `shared_parse` comes from [`shared_parse_tokens`] with the same `opts`.
pub fn execute_dupes_sharing_parse_with_delta(
    opts: &DupesOptions<'_>,
    files: Vec<fallow_types::discover::DiscoveredFile>,
    shared_parse: &SharedParseTokens,
    delta_slot: Option<&AuditDupeDeltaSlot>,
) -> Result<DupesResult, ExitCode> {
    let pre = PreDiscoveredFiles {
        files,
        shared_parse: Some(shared_parse),
        delta_slot,
    };
    super::execute_dupes_inner(opts, Some(pre))
}

/// An empty token store for a duplication run with `opts`.
///
/// Defers non-focus tokenization when the run is uncached, exact, focused, and
/// `file_count` reaches the shingle filter threshold.
#[must_use]
pub fn shared_parse_tokens(
    opts: &DupesOptions<'_>,
    file_count: Option<usize>,
) -> SharedParseTokens {
    let config = opts.run.config();
    let dupes_config = super::build_dupes_config(opts, &config.duplicates);
    let large_enough =
        file_count.is_some_and(|count| count >= dupes_config.min_corpus_size_for_shingle_filter);
    if opts.no_cache
        && !dupes_config.near
        && large_enough
        && let Some(focus_files) = opts.changed_files
    {
        SharedParseTokens::new_focused(&config.root, &dupes_config, focus_files)
    } else {
        SharedParseTokens::new(&config.root, &dupes_config)
    }
}

pub(super) fn run_duplication_analysis(
    opts: &DupesOptions<'_>,
    config: &ResolvedConfig,
    pre: &PreDiscoveredFiles<'_>,
    dupes_config: &fallow_config::DuplicatesConfig,
    changed_files: Option<&rustc_hash::FxHashSet<std::path::PathBuf>>,
) -> DuplicationAnalysis {
    let cache_dir = (!opts.no_cache).then_some(config.cache_dir.as_path());
    let dupes_config = &fallow_engine::duplicates::with_stale_marker_check(dupes_config, config);
    let files = pre.files.as_slice();
    if let Some(shared_parse) = pre.shared_parse {
        let changed_files =
            changed_files.map(|changed| changed.iter().cloned().collect::<Vec<_>>());
        return fallow_engine::duplicates::find_duplicates_sharing_parse_with_delta(
            &fallow_engine::duplicates::SharedParseDuplicationRequest {
                root: &config.root,
                files,
                config: dupes_config,
                changed_files: changed_files.as_deref(),
                cache_dir,
                shared_parse,
                delta_slot: pre.delta_slot,
            },
        );
    }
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
pub(super) fn dupes_probe_request<'a>(
    opts: &DupesOptions<'a>,
) -> crate::combined::report_probes::ProbeRequest<'a> {
    use crate::combined::report_probes::{NextStepsProbes, ProbeRequest};
    let next_steps = if matches!(opts.output, fallow_config::OutputFormat::Json)
        && crate::report::suggestions::suggestions_enabled()
        && opts.trace.is_none()
    {
        NextStepsProbes::Dupes
    } else {
        NextStepsProbes::None
    };
    ProbeRequest {
        root: opts.root,
        next_steps,
        head: false,
        snapshot_impact: false,
    }
}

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
/// resolved it. They come from the resolved run.
pub(super) fn resolve_change_scope_for_pre_discovered_files(
    opts: &DupesOptions<'_>,
    config: &ResolvedConfig,
    request: ChangeScopeRequest<'_>,
) -> Result<ChangeScope, ExitCode> {
    let resolved_earlier = request.cache.is_some_and(PackageBaselineCache::is_resolved);
    if !request.reads_package_baselines(config) || resolved_earlier {
        return resolve_change_scope(opts, config, request, &[]);
    }
    resolve_change_scope(opts, config, request, opts.run.workspaces())
}

type OpenedSessionResult = fallow_engine::EngineResult<fallow_engine::session::AnalysisSession>;

/// Resolve `--changed-since` to a concrete file set up front so the focused
/// fast path engages (shingle prefilter + extraction-time interval pruning)
/// instead of a full-corpus scan followed by a redundant post-filter.
///
/// `opts.changed_files` is set by the audit driver; the standalone dupes CLI
/// only sets `opts.changed_since`. Returns `None` when neither apply or when
/// the git lookup fails (caller falls back to the full-corpus path).
fn resolve_changed_since(
    opts: &DupesOptions<'_>,
) -> Option<rustc_hash::FxHashSet<std::path::PathBuf>> {
    if opts.changed_files.is_some() {
        return None;
    }
    let git_ref = opts.changed_since?;
    crate::requests::resolve_changed_since(opts.root, git_ref)
}

/// Resolve `--changed-since` alongside workspace and file discovery when a
/// standalone run needs both.
pub(super) fn resolve_changed_since_and_session(
    opts: &DupesOptions<'_>,
    config: &ResolvedConfig,
    has_pre_discovered: bool,
) -> (
    Option<rustc_hash::FxHashSet<std::path::PathBuf>>,
    Option<OpenedSessionResult>,
) {
    let Some(git_ref) = opts
        .changed_since
        .filter(|_| !has_pre_discovered && opts.changed_files.is_none())
    else {
        return (resolve_changed_since(opts), None);
    };
    let root = opts.root;
    // Defer tracing warnings from discovery until git ref resolution finishes
    // so an invalid-ref warning always prints before discovery warnings.
    let defer_logs = crate::log_writer::defer_tracing_stderr();
    let (changed_result, session_res) = std::thread::scope(|scope| {
        let changed_handle = std::thread::Builder::new()
            .name("fallow-changed-since".to_owned())
            .spawn_scoped(scope, move || {
                fallow_engine::changed_files::changed_files(root, git_ref)
            });
        let session_res = crate::cli_production::open_session(opts.run, config);
        let changed_result = match changed_handle {
            Ok(handle) => match handle.join() {
                Ok(result) => result,
                Err(panic) => std::panic::resume_unwind(panic),
            },
            Err(_) => fallow_engine::changed_files::changed_files(root, git_ref),
        };
        (changed_result, session_res)
    });
    let changed = crate::requests::record_changed_since_result(git_ref, changed_result);
    drop(defer_logs);
    (changed, Some(session_res))
}
