//! The duplication detector runs of `fallow duplication`, and the audit view of
//! their result.

use crate::duplication::DuplicationFlags;
use fallow_config::ResolvedConfig;
use fallow_engine::audit::audit_run::DuplicationView;
use fallow_engine::duplication::{AuditDupeDeltaSlot, SharedParseTokens};

use std::process::ExitCode;

use fallow_engine::change_scope::{ChangeScope, ChangeScopeRequest, PackageBaselineCache};

use super::{DuplicationOptions, DuplicationResult, DuplicationResultFlags, resolve_change_scope};

impl DuplicationResult {
    /// The duplication analysis of this result, as `fallow audit` reads it.
    pub(crate) fn audit_view(&self) -> DuplicationView<'_> {
        DuplicationView {
            range_marker_problems: &self.report.range_marker_problems,
            clone_groups: self.report.clone_groups.iter().collect(),
            ignored_groups: &self.ignored_clone_groups,
            root: &self.config.root,
            duplication_percentage: self.report.stats.duplication_percentage,
            threshold: self.threshold,
            config: &self.config,
        }
    }
}

/// Message for the one flag pair `duplication` cannot serve at once.
///
/// The refusal and the reason for it are separate strings so the terminal shows
/// the actionable half on one line. As a single sentence this soft-wrapped to
/// four lines and buried "run one or the other" at the end of the fourth.
pub(super) const TOP_WITH_GROUP_BY_MESSAGE: &str =
    "--top and --group-by cannot be combined on duplication";

/// The `hint:` half of [`TOP_WITH_GROUP_BY_MESSAGE`].
pub(super) const TOP_WITH_GROUP_BY_HINT: &str = "run one flag or the other; per-bucket stats cover every \
     clone group in the bucket, so a global top-N would leave them describing groups the listing \
     no longer holds";

/// Refuse `--top` together with `--group-by` instead of dropping one of them.
///
/// A grouped bucket describes every finding it contains. A display cap within
/// a bucket would need separate counts for shown and omitted findings.
pub(super) fn validate_flag_combination(opts: &DuplicationOptions<'_>) -> Result<(), ExitCode> {
    if opts.top.is_some() && opts.group_by.is_some() {
        return Err(crate::error::emit_error_with_hint(
            TOP_WITH_GROUP_BY_MESSAGE,
            TOP_WITH_GROUP_BY_HINT,
            crate::exit_codes::INVALID_INPUT,
            opts.output,
        ));
    }
    Ok(())
}

/// The `parse-error` gate of the standalone command, and the number of files
/// that failed an armed gate.
///
/// `audit` and the bare run apply the gate over all their sections, so the
/// outcome is `None` there.
pub(super) fn parse_error_gate(
    result: &DuplicationResult,
    owns_exit_code: bool,
) -> (Option<fallow_output::GateOutcome>, usize) {
    if !result.config.fail_on_parse_error() {
        return (None, 0);
    }
    let files =
        crate::gates::parse_degraded_files(&result.config.root, &result.workspace_diagnostics);
    let outcome = crate::gates::parse_error_outcome(owns_exit_code, true, &files);
    (outcome, files.len())
}

/// Print the stderr reason of each failed gate that the report does not state.
pub(super) fn print_failed_gates(
    result: &DuplicationResult,
    gates: Option<&fallow_output::GateOutcomes>,
) {
    let threshold = gates
        .and_then(|gates| gates.get(&fallow_output::GateName::DuplicationThreshold))
        .filter(|gate| gate.status == fallow_output::GateStatus::Fail)
        .and_then(|gate| gate.threshold);
    if let Some(limit) = threshold {
        errln!(
            "Duplication ({:.1}%) exceeds threshold ({limit:.1}%)",
            result.report.stats.duplication_percentage
        );
    }

    // Evaluated even when the threshold gate already failed. The duplication
    // percentage is printed in the report, a stale baseline is not, so
    // returning on the threshold first would exit 1 without a word about the
    // baseline the user explicitly gated on.
    crate::baseline_gate::gate_failed(
        result.baseline_staleness.as_ref(),
        result
            .flags
            .contains(DuplicationResultFlags::FAIL_ON_STALE_BASELINE),
        fallow_engine::baseline::BaselineKind::Duplication,
        &result.config.root,
    );

    if let Some(outcome) = gates
        .and_then(|gates| gates.get(&fallow_output::GateName::ParseError))
        .filter(|outcome| outcome.fails_run())
    {
        crate::gates::print_parse_error_gate_failure(&outcome.files);
    }
}

/// Print a stderr note for the `test` clone groups that `duplication.tests`
/// hid.
pub(super) fn print_test_minimum_note(stats: &fallow_engine::duplication::DuplicationStats) {
    let hidden = stats.clone_groups_below_test_minimum;
    if hidden == 0 {
        return;
    }
    let noun = if hidden == 1 { "group" } else { "groups" };
    errln!("note: hid {hidden} test clone {noun} below the test minimum");
    errln!("  (duplication.tests.minTokens and duplication.tests.minLines)");
}

/// The files of a duplication run that an earlier analysis of the run
/// walked, with the tokens that its parse gave.
pub(super) struct PreDiscoveredFiles<'a> {
    pub(super) files: Vec<fallow_types::discover::DiscoveredFile>,
    pub(super) symlinks: fallow_types::discover::DiscoveredSymlinks,
    pub(super) shared_parse: Option<&'a SharedParseTokens>,
    pub(super) delta_slot: Option<&'a AuditDupeDeltaSlot>,
}

impl PreDiscoveredFiles<'_> {
    pub(super) fn source<'a>(&'a self, config: &'a ResolvedConfig) -> super::DuplicationSource<'a> {
        super::DuplicationSource::Walk {
            config,
            files: &self.files,
            symlinks: Some(&self.symlinks),
            shared_parse: self.shared_parse,
            delta_slot: self.delta_slot,
        }
    }
}

/// Run duplication analysis using a pre-discovered file list (e.g. from the dead-code
/// pipeline). Skips re-running `discover_files`, mirroring the audit/combined-mode path
/// that already shares parsed modules with health.
pub fn execute_duplication_with_files(
    opts: &DuplicationOptions<'_>,
    files: Vec<fallow_types::discover::DiscoveredFile>,
    symlinks: fallow_types::discover::DiscoveredSymlinks,
) -> Result<DuplicationResult, ExitCode> {
    let pre = PreDiscoveredFiles {
        files,
        symlinks,
        shared_parse: None,
        delta_slot: None,
    };
    super::execute_duplication_inner(opts, Some(pre))
}

/// [`execute_duplication_with_files`] that takes the tokens of each file from
/// `shared_parse` when the token cache has no entry for it, and optionally
/// captures the tokenized corpus into `delta_slot` for an in-memory audit base
/// pass. `shared_parse` comes from [`shared_parse_tokens`] with the same `opts`.
pub fn execute_duplication_sharing_parse_with_delta(
    opts: &DuplicationOptions<'_>,
    files: Vec<fallow_types::discover::DiscoveredFile>,
    symlinks: fallow_types::discover::DiscoveredSymlinks,
    shared_parse: &SharedParseTokens,
    delta_slot: Option<&AuditDupeDeltaSlot>,
) -> Result<DuplicationResult, ExitCode> {
    let pre = PreDiscoveredFiles {
        files,
        symlinks,
        shared_parse: Some(shared_parse),
        delta_slot,
    };
    super::execute_duplication_inner(opts, Some(pre))
}

/// An empty token store for a duplication run with `opts`.
///
/// Defers non-focus tokenization when the run is uncached, exact, focused, and
/// `file_count` reaches the shingle filter threshold.
#[must_use]
pub fn shared_parse_tokens(
    opts: &DuplicationOptions<'_>,
    file_count: Option<usize>,
) -> SharedParseTokens {
    let config = opts.run.config();
    let duplication_config = super::build_duplication_config(opts, &config.duplication);
    let large_enough = file_count
        .is_some_and(|count| count >= duplication_config.min_corpus_size_for_shingle_filter);
    if opts.flags.contains(DuplicationFlags::NO_CACHE) && !duplication_config.near {
        if large_enough && let Some(focus_files) = opts.changed_files {
            SharedParseTokens::new_focused(&config.root, &duplication_config, focus_files)
        } else {
            SharedParseTokens::new_compact(&config.root, &duplication_config)
        }
    } else {
        SharedParseTokens::new(&config.root, &duplication_config)
    }
}

/// The project config with the options of this run applied. The flag and the
/// `failOnParseError` key arm one gate, so the config holds its state.
pub(super) fn run_config(opts: &DuplicationOptions<'_>) -> ResolvedConfig {
    let mut config = opts.run.config().clone();
    config.duplication = super::build_duplication_config(opts, &config.duplication);
    config.runtime.insert(fallow_types::flag_set!(
        fallow_config::ResolvedConfigFlags {
            FAIL_ON_PARSE_ERROR: opts.flags.contains(DuplicationFlags::FAIL_ON_PARSE_ERROR),
        }
    ));
    config
}

/// Retain a copy of the unfiltered clone groups for combined health when
/// severity, display or scope filters can narrow `report`.
pub(super) fn unfiltered_for_health(
    report: &super::DuplicationReport,
    opts: &DuplicationOptions<'_>,
    effective_changed_files: Option<&rustc_hash::FxHashSet<std::path::PathBuf>>,
    change_scope: &fallow_engine::change_scope::ChangeScope,
) -> Option<std::sync::Arc<super::DuplicationReport>> {
    if !opts
        .flags
        .contains(DuplicationFlags::RETAIN_UNFILTERED_REPORT)
    {
        return None;
    }
    let will_filter = opts.baseline_path.is_some()
        || opts.top.is_some()
        || opts.scope.is_some()
        || opts.workspace.is_some()
        || opts.changed_workspaces.is_some()
        || opts.changed_since.is_some()
        || opts.diff_index.is_some()
        || effective_changed_files.is_some()
        || !change_scope.package_baselines().is_empty()
        || fallow_engine::duplication::clone_severities_can_remove_groups(
            opts.run.config(),
            opts.run.run().command(),
        )
        || (opts.flags.contains(DuplicationFlags::USE_SHARED_DIFF_INDEX)
            && crate::report::ci::diff_filter::shared_diff_index().is_some());
    will_filter.then(|| {
        std::sync::Arc::new(super::DuplicationReport {
            clone_groups: report.clone_groups.clone(),
            near_clone_groups: Vec::new(),
            clone_families: Vec::new(),
            mirrored_directories: Vec::new(),
            range_marker_problems: Vec::new(),
            stale_suppressions: Vec::new(),
            stats: report.stats.clone(),
            test_harness_profile: report.test_harness_profile.clone(),
        })
    })
}

pub(super) fn result_flags(
    opts: &DuplicationOptions<'_>,
    ignore_imports: bool,
    reuses_files: bool,
) -> super::DuplicationResultFlags {
    fallow_types::flag_set!(super::DuplicationResultFlags {
        IGNORE_IMPORTS: ignore_imports,
        REUSES_FILES: reuses_files,
        EXPLAIN_SKIPPED: opts.flags.contains(DuplicationFlags::EXPLAIN_SKIPPED),
        INCLUDE_FRAGMENTS: opts.flags.contains(DuplicationFlags::INCLUDE_FRAGMENTS),
        FAIL_ON_STALE_BASELINE: opts
            .flags
            .contains(DuplicationFlags::FAIL_ON_STALE_BASELINE),
        FAIL_ON_FINDINGS: opts.flags.contains(DuplicationFlags::FAIL_ON_FINDINGS),
    })
}

/// Count all errors before the display limit removes any groups.
pub(super) fn measure_clones(
    report: &mut super::DuplicationReport,
    opts: &DuplicationOptions<'_>,
    config: &ResolvedConfig,
    diagnostics: &mut Vec<fallow_config::WorkspaceDiagnostic>,
) -> fallow_engine::duplication::CloneMeasurement {
    let clones = fallow_engine::duplication::measure_clones(
        report,
        config,
        fallow_engine::duplication::CloneGatePolicy {
            command: opts.run.run().command(),
            selected: opts.overrides.rules.selected(),
            threshold: config.duplication.threshold,
            promote: opts.flags.contains(DuplicationFlags::FAIL_ON_FINDINGS),
        },
        diagnostics,
    );
    if let Some(n) = opts.top {
        super::apply_top(report, n, &config.root);
    }
    clones
}

/// The diagnostics of a duplication walk, with each file that the detector
/// could not read or parse and each `duplication.ignore` glob that matches no
/// file. A run that reuses the discovery of the dead-code pass takes none of
/// them: the dead-code section states them.
pub(super) fn session_diagnostics(
    session: &fallow_engine::programmatic::AnalysisSession,
    opts: &DuplicationOptions<'_>,
    analysis: &fallow_engine::duplication::DuplicationAnalysis,
) -> Vec<fallow_config::WorkspaceDiagnostic> {
    let mut diagnostics = session.workspace_diagnostics().to_vec();
    let requested = opts.overrides.rules.explicit();
    diagnostics.extend(
        fallow_engine::requested_rule_off::requested_rule_off_diagnostics(
            session.config(),
            requested,
            fallow_engine::requested_rule_off::requested_rules_run_by_overrides(
                session.config(),
                session.files(),
                requested,
                fallow_types::rules::RuleSurface::Duplication,
            ),
            false,
        ),
    );
    diagnostics.extend(
        fallow_engine::ignore_list_notes::duplication_ignore_diagnostics(
            session.config(),
            session.files(),
        ),
    );
    diagnostics.extend(analysis.source_problems.report(session.config()));
    diagnostics
}

/// The stderr notes of a standalone run: the `--performance` panel and the
/// `duplication.ignore` globs that match no file.
pub(super) fn print_run_notes(result: &DuplicationResult, opts: &DuplicationOptions<'_>) {
    if opts.flags.contains(DuplicationFlags::PERFORMANCE) {
        super::print_duplication_performance(result, opts.output);
    }
    crate::report::config_pattern_text::print_section_stderr_notes(
        &result.workspace_diagnostics,
        opts.output,
        opts.flags.contains(DuplicationFlags::QUIET),
    );
}

/// Resolve the change scope when the caller discovered the files. The
/// package map needs workspaces only when no earlier analysis of the run
/// resolved it. They come from the resolved run.
pub(super) fn resolve_change_scope_for_pre_discovered_files(
    opts: &DuplicationOptions<'_>,
    config: &ResolvedConfig,
    request: ChangeScopeRequest<'_>,
) -> Result<ChangeScope, ExitCode> {
    let resolved_earlier = request.cache.is_some_and(PackageBaselineCache::is_resolved);
    if !request.reads_package_baselines(config) || resolved_earlier {
        return resolve_change_scope(opts, config, request, &[]);
    }
    resolve_change_scope(opts, config, request, opts.run.workspaces())
}

type OpenedSessionResult =
    fallow_engine::EngineResult<fallow_engine::programmatic::AnalysisSession>;

/// Resolve `--changed-since` to a concrete file set up front so the focused
/// fast path engages (shingle prefilter + extraction-time interval pruning)
/// instead of a full-corpus scan followed by a redundant post-filter.
///
/// `opts.changed_files` is set by the audit driver; the standalone duplication CLI
/// only sets `opts.changed_since`. Returns `None` when neither apply or when
/// the git lookup fails (caller falls back to the full-corpus path).
fn resolve_changed_since(
    opts: &DuplicationOptions<'_>,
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
    opts: &DuplicationOptions<'_>,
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
