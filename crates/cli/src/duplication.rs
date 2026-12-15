use crate::report::ReportContextFlags;
use std::process::ExitCode;
use std::time::{Duration, Instant};

use fallow_config::{OutputFormat, ResolvedConfig};
use fallow_engine::change_scope::{ChangeScope, ChangeScopeOwner, ChangeScopeRequest};
use fallow_types::duplication::{DefaultIgnoreSkips, DuplicationReport};

use self::baseline_file::apply_duplication_baseline;
use crate::baseline::DuplicationBaselineData;
use crate::check::resolve_workspace_scope;
use crate::report;
use crate::{error::emit_input_error, exit_codes::INVALID_INPUT};
use fallow_engine::duplication::apply_top;
use fallow_engine::workspace_scope::WorkspaceScope;

#[derive(Clone, Copy, clap::ValueEnum)]
pub enum DuplicationMode {
    #[value(alias = "strict", alias = "mild")]
    Exact,
    Structural,
    #[value(alias = "semantic")]
    Loose,
    #[value(hide = true)]
    Weak,
}

impl From<DuplicationMode> for fallow_config::DetectionMode {
    fn from(mode: DuplicationMode) -> Self {
        match mode {
            DuplicationMode::Exact => Self::Exact,
            DuplicationMode::Structural => Self::Structural,
            DuplicationMode::Loose => Self::Loose,
            DuplicationMode::Weak => Self::Weak,
        }
    }
}

impl From<fallow_config::DetectionMode> for DuplicationMode {
    fn from(mode: fallow_config::DetectionMode) -> Self {
        match mode {
            fallow_config::DetectionMode::Exact => Self::Exact,
            fallow_config::DetectionMode::Structural => Self::Structural,
            fallow_config::DetectionMode::Loose => Self::Loose,
            fallow_config::DetectionMode::Weak => Self::Weak,
        }
    }
}

#[path = "duplication_flags.rs"]
mod flags;
pub use flags::{DuplicationFlags, DuplicationRenderFlags, DuplicationResultFlags};

/// Options from `fallow duplication`. Omitted values use the project config.
#[derive(Clone, Copy, Default)]
pub struct DuplicationOverrides {
    /// Detection mode. `None` falls back to the config value.
    pub mode: Option<DuplicationMode>,
    /// Enable function-scoped near-miss clone detection.
    pub near: bool,
    /// Failure threshold percentage. `None` falls back to config.
    pub threshold: Option<f64>,
    /// Minimum token count. `None` falls back to config.
    pub min_tokens: Option<usize>,
    /// Minimum line count. `None` falls back to config.
    pub min_lines: Option<usize>,
    /// Minimum instances per group. The CLI requires at least two.
    pub min_occurrences: Option<usize>,
    pub skip_local: bool,
    /// Omit symlinked clone instances.
    pub ignore_symlinks: Option<bool>,
    pub cross_language: bool,
    /// Exclude imports, re-exports and top-level static `require` bindings.
    pub ignore_imports: Option<bool>,
}

impl DuplicationOverrides {
    pub fn inputs(&self) -> fallow_config::DuplicationInputs {
        fallow_config::DuplicationInputs {
            mode: self.mode.map(fallow_config::DetectionMode::from),
            near: self.near.then_some(true),
            min_tokens: self.min_tokens,
            min_lines: self.min_lines,
            min_occurrences: self.min_occurrences,
            threshold: self.threshold,
            skip_local: self.skip_local.then_some(true),
            cross_language: self.cross_language.then_some(true),
            ignore_imports: self.ignore_imports,
            ignore_symlinks: self.ignore_symlinks,
        }
    }
}

pub struct DuplicationOptions<'a> {
    pub root: &'a std::path::Path,
    pub output: OutputFormat,
    pub json_style: crate::json_style::JsonStyle,
    /// Flags for this request.
    pub(crate) flags: DuplicationFlags,
    /// CLI overrides of the `duplication` config.
    pub overrides: DuplicationOverrides,
    /// Join `[PATH]` to the root and combine it with workspace roots before diff filtering.
    pub scope: Option<std::path::PathBuf>,
    pub top: Option<usize>,
    pub baseline_path: Option<&'a std::path::Path>,
    pub save_baseline_path: Option<&'a std::path::Path>,
    /// The duplication analysis of the resolved run.
    pub run: fallow_engine::resolved_run::Runnable<'a>,
    pub trace: Option<&'a str>,
    pub changed_since: Option<&'a str>,
    pub diff_index: Option<&'a crate::report::ci::diff_filter::DiffIndex>,
    pub changed_files: Option<&'a rustc_hash::FxHashSet<std::path::PathBuf>>,
    /// Who owns the change scope. `audit` owns it, so its runs never read
    /// `workspaces.changedSince`.
    pub change_scope_owner: ChangeScopeOwner,
    pub workspace: Option<&'a [String]>,
    pub changed_workspaces: Option<&'a str>,
    /// Validate `--group-by` even though the standalone report is ungrouped.
    pub group_by: Option<crate::GroupBy>,
}

/// Parse a `--trace` spec string into (file_path, line_number).
///
/// Returns `Err` with a human-readable message on invalid input.
fn parse_trace_spec(spec: &str) -> Result<(&str, usize), &'static str> {
    let (file_path, line_str) = spec
        .rsplit_once(':')
        .ok_or("--trace requires FILE:LINE (e.g., src/utils.ts:42) or dup:<fingerprint> (e.g., dup:f42424e8)")?;
    let line: usize = match line_str.parse() {
        Ok(l) if l > 0 => l,
        _ => return Err("--trace LINE must be a positive integer"),
    };
    Ok((file_path, line))
}

/// Resolve a `--trace` spec, print the clone-trace deep-dive, and return the
/// process exit code. Two address forms: `dup:<fp>` resolves a clone group by
/// its stable content fingerprint (discoverable from the listing or
/// `--format json`); `FILE:LINE` resolves the clone(s) containing a source
/// location.
fn run_clone_trace(
    report: &fallow_types::duplication::DuplicationReport,
    root: &std::path::Path,
    trace_spec: &str,
    output: OutputFormat,
    json_style: crate::json_style::JsonStyle,
) -> ExitCode {
    if let Err(message) = fallow_config::reject_legacy_clone_handle(trace_spec) {
        return emit_input_error(message, output);
    }
    let (trace_result, not_found) = if let Some(fp) =
        trace_spec.strip_prefix(fallow_engine::duplication::FINGERPRINT_PREFIX)
    {
        let fingerprint = format!("{}{fp}", fallow_engine::duplication::FINGERPRINT_PREFIX);
        let result = fallow_engine::trace::trace_clone_by_fingerprint(report, root, &fingerprint);
        (
            result,
            format!("no clone group with fingerprint {fingerprint}"),
        )
    } else {
        let (file_path, line) = match parse_trace_spec(trace_spec) {
            Ok(parsed) => parsed,
            Err(msg) => return emit_input_error(msg, output),
        };
        let result = fallow_engine::trace::trace_clone(report, root, file_path, line);
        (result, format!("no clone found at {file_path}:{line}"))
    };
    if trace_result.matched_instance.is_none() {
        return emit_input_error(&not_found, output);
    }
    crate::report::print_clone_trace(&trace_result, root, output, json_style);
    ExitCode::SUCCESS
}

/// The `DuplicationConfig` of a `fallow duplication` run: the CLI overrides over
/// the config file, through [`fallow_config::DuplicationConfig::merged`]. An
/// absent flag keeps the value of the config, so `duplication.minLines = 8` in
/// the config holds without `--min-lines`.
fn build_duplication_config(
    opts: &DuplicationOptions<'_>,
    toml_duplication: &fallow_config::DuplicationConfig,
) -> fallow_config::DuplicationConfig {
    toml_duplication.merged_for_selected_run(&opts.overrides.inputs())
}

/// Check whether duplication percentage exceeds the configured threshold.
///
pub fn exceeds_threshold(threshold: f64, duplication_percentage: f64) -> bool {
    duplication_percentage > threshold
}

/// Result of executing duplication analysis without printing.
pub struct DuplicationResult {
    pub package_baselines: Vec<fallow_output::PackageBaselineStatus>,
    pub report: DuplicationReport,
    pub default_ignore_skips: DefaultIgnoreSkips,
    /// The clone groups that `duplication.ignoredClones` hid from `report`.
    pub ignored_clone_groups: Vec<fallow_engine::duplication::IgnoredCloneGroup>,
    pub config: ResolvedConfig,
    pub elapsed: Duration,
    pub threshold: Option<f64>,
    /// Effective `minOccurrences` (CLI override merged with config). Used by
    /// the human-format note to display the value that was actually applied;
    /// `config.duplication.min_occurrences` only carries the toml value.
    pub min_occurrences: usize,
    pub(crate) flags: DuplicationResultFlags,
    /// Workspace, source-discovery, and analysis-stage diagnostics as THIS
    /// analysis saw them, mirroring `CheckResult::workspace_diagnostics` and
    /// the programmatic `DuplicationProgrammaticOutput`. Combined mode runs the
    /// duplication walk concurrently with the dead-code walk whenever a
    /// per-analysis `production` split stops them from sharing a file list, and
    /// each walk replaces the process registry's source-discovery set for the
    /// root, so only a by-value snapshot answers "what did the duplication walk skip"
    /// the same way on every run (issue #2366). Empty when the run reused
    /// another analysis's discovery: that analysis carries the same list.
    pub workspace_diagnostics: Vec<fallow_config::WorkspaceDiagnostic>,
    /// When a baseline was loaded: this run's view of it, for the opt-in
    /// stale-baseline gate.
    pub baseline_staleness: Option<crate::baseline_gate::LoadedBaselineStaleness>,
    /// The detection report before the baseline and scope filters, when
    /// `DuplicationOptions::retain_unfiltered_report` was set.
    pub unfiltered_report: Option<DuplicationReport>,
}

/// Run duplication analysis, filtering, and baseline handling. Returns results without printing.
pub fn execute_duplication(opts: &DuplicationOptions<'_>) -> Result<DuplicationResult, ExitCode> {
    execute_duplication_inner(opts, None)
}

pub use analysis::{execute_duplication_with_files, shared_parse_tokens};

/// Apply the changed-files, diff-index, workspace-scope, and top-N filters to
/// the duplication report in order. Mirrors the standalone scoping pipeline.
fn filter_duplication_report(
    report: &mut DuplicationReport,
    opts: &DuplicationOptions<'_>,
    config: &ResolvedConfig,
    change_scope: &ChangeScope,
) -> Result<(), ExitCode> {
    let diff_index = match opts.diff_index {
        Some(index) => Some(index),
        None if opts.flags.contains(DuplicationFlags::USE_SHARED_DIFF_INDEX) => {
            crate::report::ci::diff_filter::shared_diff_index()
        }
        None => None,
    };
    let ws_roots = resolve_workspace_scope(
        opts.root,
        opts.workspace,
        opts.changed_workspaces,
        &config.workspace_patterns,
        opts.output,
    )?;
    let ws_roots = WorkspaceScope::with_root(ws_roots, opts.scope.as_ref());
    fallow_engine::duplication::apply_scope(
        report,
        &fallow_engine::duplication::DuplicationScope {
            changes: Some(change_scope),
            diff: diff_index,
            workspace_roots: ws_roots.as_ref(),
        },
        &config.root,
    );

    if let Some(n) = opts.top {
        apply_top(report, n, &config.root);
    }
    fallow_engine::duplication::apply_duplication_stale_severities(
        &mut report.stale_suppressions,
        config,
        opts.flags.contains(DuplicationFlags::FAIL_ON_FINDINGS),
    );
    Ok(())
}

/// Message for the one flag pair `duplication` cannot serve at once.
///
/// The refusal and the reason for it are separate strings so the terminal shows
/// the actionable half on one line. As a single sentence this soft-wrapped to
/// four lines and buried "run one or the other" at the end of the fourth.
const TOP_WITH_GROUP_BY_MESSAGE: &str = "--top and --group-by cannot be combined on duplication";

/// The `hint:` half of [`TOP_WITH_GROUP_BY_MESSAGE`].
const TOP_WITH_GROUP_BY_HINT: &str = "run one flag or the other; per-bucket stats cover every \
     clone group in the bucket, so a global top-N would leave them describing groups the listing \
     no longer holds";

/// Refuse `--top` together with `--group-by` instead of dropping one of them.
///
/// A grouped bucket describes every finding it contains. A display cap within
/// a bucket would need separate counts for shown and omitted findings.
fn validate_duplication_flag_combination(opts: &DuplicationOptions<'_>) -> Result<(), ExitCode> {
    if opts.top.is_some() && opts.group_by.is_some() {
        return Err(crate::error::emit_error_with_hint(
            TOP_WITH_GROUP_BY_MESSAGE,
            TOP_WITH_GROUP_BY_HINT,
            INVALID_INPUT,
            opts.output,
        ));
    }
    Ok(())
}

/// The change-scope request of one `duplication` run.
fn change_scope_request<'a>(
    opts: &DuplicationOptions<'_>,
    files: Option<&'a rustc_hash::FxHashSet<std::path::PathBuf>>,
) -> ChangeScopeRequest<'a> {
    ChangeScopeRequest {
        owner: opts.change_scope_owner,
        global_ref: opts.changed_since.is_some(),
        files,
        cache: Some(crate::requests::package_baseline_cache()),
        no_package_baselines: opts.flags.contains(DuplicationFlags::NO_PACKAGE_BASELINES),
    }
}

fn resolve_change_scope(
    opts: &DuplicationOptions<'_>,
    config: &ResolvedConfig,
    request: ChangeScopeRequest<'_>,
    workspaces: &[fallow_config::WorkspaceInfo],
) -> Result<ChangeScope, ExitCode> {
    let scope = ChangeScope::resolve(request, config, workspaces).map_err(|err| {
        emit_input_error(&format!("Workspace baseline error: {err}"), opts.output)
    })?;
    crate::requests::warn_if_package_baselines_stood_down(&scope);
    Ok(scope)
}

fn execute_duplication_inner(
    opts: &DuplicationOptions<'_>,
    pre_discovered: Option<analysis::PreDiscoveredFiles<'_>>,
) -> Result<DuplicationResult, ExitCode> {
    let start = Instant::now();

    validate_duplication_flag_combination(opts)?;

    let mut config = opts.run.config().clone();

    let duplication_config = build_duplication_config(opts, &config.duplication);
    config.duplication = duplication_config.clone();

    let (changed_files_from_since, opened_session) =
        analysis::resolve_changed_since_and_session(opts, &config, pre_discovered.is_some());
    let effective_changed_files: Option<&rustc_hash::FxHashSet<std::path::PathBuf>> =
        opts.changed_files.or(changed_files_from_since.as_ref());
    let change_scope_request = change_scope_request(opts, effective_changed_files);

    let mut workspace_diagnostics = Vec::new();
    let (analysis, change_scope) = match pre_discovered {
        Some(pre) => {
            let change_scope =
                resolve_change_scope_for_pre_discovered_files(opts, &config, change_scope_request)?;
            crate::requests::measure_changed_since_scope(&pre.files);
            let analysis = fallow_engine::programmatic::run_duplication(PreparedDuplication {
                source: pre.source(&config),
                config: &duplication_config,
                changed_files: effective_changed_files,
                cache_dir: (!opts.flags.contains(DuplicationFlags::NO_CACHE))
                    .then_some(config.cache_dir.as_path()),
            });
            (analysis, change_scope)
        }
        None => {
            let session = opened_session
                .unwrap_or_else(|| crate::cli_production::open_session(opts.run, &config))
                .map_err(|err| emit_input_error(&format!("Analysis error: {err}"), opts.output))?;
            crate::requests::measure_changed_since_scope(session.files());
            let change_scope =
                resolve_change_scope(opts, &config, change_scope_request, session.workspaces())?;
            let analysis = fallow_engine::programmatic::run_duplication(PreparedDuplication {
                source: DuplicationSource::Session(&session),
                config: &duplication_config,
                changed_files: effective_changed_files,
                cache_dir: (!opts.flags.contains(DuplicationFlags::NO_CACHE))
                    .then_some(session.config().cache_dir.as_path()),
            });
            workspace_diagnostics = analysis::session_workspace_diagnostics(&session);
            (analysis, change_scope)
        }
    };
    let fallow_engine::duplication::DuplicationAnalysis {
        mut report,
        default_ignore_skips,
        ignored_clone_groups,
    } = analysis;

    if let Some(trace_spec) = opts.trace {
        fallow_engine::duplication::apply_scope(
            &mut report,
            &fallow_engine::duplication::DuplicationScope {
                changes: Some(&change_scope),
                diff: None,
                workspace_roots: None,
            },
            &config.root,
        );
        // The trace view ran the full duplication analysis; record its find-state
        // for telemetry before the focused early-return so the Duplication workflow's
        // findings_present stays populated regardless of the output view (issue
        // #1650). A trace error (exit 2) is a failed run and is left unset.
        let code = run_clone_trace(
            &report,
            &config.root,
            trace_spec,
            opts.output,
            opts.json_style,
        );
        if code == ExitCode::SUCCESS {
            crate::run_facts::observe(|facts| facts.note_result_count(report.clone_groups.len()));
        }
        return Err(code);
    }

    let unfiltered_report = opts
        .flags
        .contains(DuplicationFlags::RETAIN_UNFILTERED_REPORT)
        .then(|| report.clone());
    // A global ref narrows detection itself, so the baseline sees the scoped
    // report and records the scope. The package map scopes only the report
    // below: the baseline compares the full report and nothing is hidden.
    save_duplication_baseline(&report, &config, opts)?;
    let baseline_staleness =
        apply_duplication_baseline(&mut report, &config, opts, effective_changed_files)?;
    filter_duplication_report(&mut report, opts, &config, &change_scope)?;

    let elapsed = start.elapsed();

    // Record volume independently of the threshold verdict.
    crate::run_facts::observe(|facts| {
        facts.note_result_count(report.clone_groups.len());
        facts.note_analysis_scale(Some(report.stats.total_files), None);
    });

    Ok(DuplicationResult {
        package_baselines: change_scope.package_baselines(),
        report,
        default_ignore_skips,
        ignored_clone_groups,
        config,
        elapsed,
        threshold: duplication_config.threshold,
        min_occurrences: duplication_config.min_occurrences,
        flags: duplication_result_flags(opts, duplication_config.ignore_imports),
        workspace_diagnostics,
        baseline_staleness,
        unfiltered_report,
    })
}

fn duplication_result_flags(
    opts: &DuplicationOptions<'_>,
    ignore_imports: bool,
) -> DuplicationResultFlags {
    fallow_types::flag_set!(DuplicationResultFlags {
        IGNORE_IMPORTS: ignore_imports,
        EXPLAIN_SKIPPED: opts.flags.contains(DuplicationFlags::EXPLAIN_SKIPPED),
        INCLUDE_FRAGMENTS: opts.flags.contains(DuplicationFlags::INCLUDE_FRAGMENTS),
        FAIL_ON_STALE_BASELINE: opts
            .flags
            .contains(DuplicationFlags::FAIL_ON_STALE_BASELINE),
        FAIL_ON_FINDINGS: opts.flags.contains(DuplicationFlags::FAIL_ON_FINDINGS),
    })
}

fn save_duplication_baseline(
    report: &DuplicationReport,
    config: &ResolvedConfig,
    opts: &DuplicationOptions<'_>,
) -> Result<(), ExitCode> {
    let Some(path) = opts.save_baseline_path else {
        return Ok(());
    };

    let mut file = fallow_engine::baseline::BaselineFile::for_update(&config.root, path)
        .map_err(|message| emit_input_error(&message, opts.output))?;
    let mut data = DuplicationBaselineData::from_report(report, &config.root);
    data.settings = fallow_engine::baseline::BaselineSettings::duplication(
        &config.duplication,
        config.production(),
    );
    file.duplication = Some(data);
    let json = serde_json::to_string_pretty(&file).map_err(|error| {
        emit_input_error(
            &format!("failed to serialize duplication baseline: {error}"),
            opts.output,
        )
    })?;
    match fallow_engine::write_guard::replace_file(
        path,
        json.as_bytes(),
        fallow_engine::write_guard::WriteTarget::Path,
    ) {
        Ok(()) => {}
        Err(e) if e.is_directory() => {
            return Err(emit_input_error(
                &format!("failed to create duplication baseline directory: {e}"),
                opts.output,
            ));
        }
        Err(e) => {
            return Err(emit_input_error(
                &format!("failed to write duplication baseline: {e}"),
                opts.output,
            ));
        }
    }
    if !opts.flags.contains(DuplicationFlags::QUIET) {
        eprintln!("Saved duplication baseline to {}", path.display());
    }
    fallow_engine::baseline_location::warn_if_in_cache_dir(path, &config.cache_dir, &config.root);
    Ok(())
}

#[path = "duplication_analysis.rs"]
pub mod analysis;
#[path = "duplication_baseline_file.rs"]
mod baseline_file;
use analysis::resolve_change_scope_for_pre_discovered_files;
use fallow_engine::programmatic::{DuplicationSource, PreparedDuplication};

/// Display settings for the duplication report.
pub struct DuplicationRenderOptions<'a> {
    pub result: &'a DuplicationResult,
    /// Flags for this request.
    pub(crate) flags: DuplicationRenderFlags,
    pub json_style: crate::json_style::JsonStyle,
}

/// Print duplication results and return the exit code.
pub fn print_duplication_result(options: &DuplicationRenderOptions<'_>) -> ExitCode {
    print_scoped_duplication_result(options, DuplicationOptOutScope::Config)
}

fn print_scoped_duplication_result(
    options: &DuplicationRenderOptions<'_>,
    opt_out_scope: DuplicationOptOutScope,
) -> ExitCode {
    print_duplication_result_with_grouping(DuplicationResultGroupingInput {
        result: options.result,
        flags: options.flags,
        opt_out_scope,
        group_by: None,
        json_style: options.json_style,
    })
}

pub fn run_duplication(opts: &DuplicationOptions<'_>) -> ExitCode {
    if let Some(code) =
        crate::baseline_gate::refuse_save_before_analysis(opts.save_baseline_path, opts.output)
    {
        return code;
    }
    let _probes =
        crate::combined::report_probes::begin(&crate::combined::report_probes::ProbeRequest {
            root: opts.root,
            next_steps: if matches!(opts.output, OutputFormat::Json)
                && crate::report::suggestions::suggestions_enabled()
                && opts.trace.is_none()
            {
                crate::combined::report_probes::NextStepsProbes::Duplication
            } else {
                crate::combined::report_probes::NextStepsProbes::None
            },
            head: false,
            snapshot_impact: false,
        });
    let result = match execute_duplication(opts) {
        Ok(r) => r,
        Err(code) => return code,
    };
    analysis::print_run_notes(&result, opts);
    let resolver = match crate::build_ownership_resolver(
        opts.group_by,
        opts.root,
        result.config.codeowners.as_deref(),
        &result.config.workspace_patterns,
        opts.output,
    ) {
        Ok(r) => r,
        Err(code) => return code,
    };
    print_duplication_result_with_grouping(DuplicationResultGroupingInput {
        result: &result,
        flags: fallow_types::flag_set!(DuplicationRenderFlags {
            QUIET: opts.flags.contains(DuplicationFlags::QUIET),
            EXPLAIN: opts.flags.contains(DuplicationFlags::EXPLAIN),
            SUMMARY: opts.flags.contains(DuplicationFlags::SUMMARY),
            SUMMARY_HEADING: true,
            SHOW_EXPLAIN_TIP: true,
        }),
        opt_out_scope: DuplicationOptOutScope::Subcommand,
        group_by: resolver,
        json_style: opts.json_style,
    })
}

/// Emit a stderr timing panel for `fallow duplication --performance`. Stays out of
/// stdout so JSON / SARIF / CodeClimate envelopes are not corrupted; the
/// panel renders only for human-readable formats so machine readers don't
/// see decorative ANSI art.
fn print_duplication_performance(result: &DuplicationResult, output: OutputFormat) {
    if !matches!(
        output,
        OutputFormat::Human
            | OutputFormat::Compact
            | OutputFormat::Markdown
            | OutputFormat::PrCommentGithub
            | OutputFormat::PrCommentGitlab
            | OutputFormat::ReviewGithub
            | OutputFormat::ReviewGitlab
    ) {
        return;
    }
    use crate::report::colorize::Colorize;
    let stats = &result.report.stats;
    let total_ms = result.elapsed.as_secs_f64() * 1000.0;
    let lines = [
        String::new(),
        "┌─ Duplication Performance ─────────────────────────"
            .dimmed()
            .to_string(),
        format!("│  total:            {total_ms:>8.1}ms")
            .dimmed()
            .to_string(),
        format!("│  files analyzed:   {:>8}", stats.total_files)
            .dimmed()
            .to_string(),
        format!("│  tokens analyzed:  {:>8}", stats.total_tokens)
            .dimmed()
            .to_string(),
        format!(
            "│  clone groups:     {:>8}  ({} instances)",
            stats.clone_groups, stats.clone_instances
        )
        .dimmed()
        .to_string(),
        format!(
            "│  duplicated lines: {:>8}  ({:.1}%)",
            stats.duplicated_lines, stats.duplication_percentage
        )
        .dimmed()
        .to_string(),
        "└───────────────────────────────────────────────────"
            .dimmed()
            .to_string(),
        String::new(),
    ];
    for line in lines {
        eprintln!("{line}");
    }
}

struct DuplicationResultGroupingInput<'a> {
    result: &'a DuplicationResult,
    flags: DuplicationRenderFlags,
    /// Select hints that apply to the active command.
    opt_out_scope: DuplicationOptOutScope,
    group_by: Option<report::OwnershipResolver>,
    json_style: crate::json_style::JsonStyle,
}

fn print_duplication_result_with_grouping(input: DuplicationResultGroupingInput<'_>) -> ExitCode {
    let result = input.result;
    let baseline_staleness = result
        .baseline_staleness
        .as_ref()
        .map(|loaded| loaded.to_envelope(0));
    let gate_outcomes =
        crate::gates::duplication_gate_outcomes(&crate::gates::DuplicationGateInputs {
            threshold: result.threshold,
            duplication_percentage: result.report.stats.duplication_percentage,
            clone_groups: result.report.stats.clone_groups,
            fail_on_findings: result
                .flags
                .contains(DuplicationResultFlags::FAIL_ON_FINDINGS),
            baseline_staleness: baseline_staleness.as_ref(),
            fail_on_stale_baseline: result
                .flags
                .contains(DuplicationResultFlags::FAIL_ON_STALE_BASELINE),
            stale_markers: &result.report.stale_suppressions,
        });
    let mut ctx = report::ReportContext {
        package_baselines: &result.package_baselines,
        root: &result.config.root,
        rules: &result.config.rules,
        workspace_diagnostics: &result.workspace_diagnostics,
        elapsed: result.elapsed,
        flags: duplication_report_flags(&input),
        type_aware: None,
        type_aware_scope: None,
        group_by: input.group_by,
        top: None,
        baseline_matched: None,
        baseline_staleness,
        finding_id_query: None,
        gate_outcomes,
        failed_parse_files: 0,
        json_style: input.json_style,
        architecture_layout: report::ArchitectureLayout::Embedded,
    };
    let quiet = input.flags.contains(DuplicationRenderFlags::QUIET);
    print_default_ignore_note(result, quiet);
    print_min_occurrences_note(result, quiet, input.opt_out_scope);
    print_reviewed_clones_note(result, quiet);
    print_near_candidates_skipped_note(result, quiet);
    print_ignore_imports_note(result, quiet, input.opt_out_scope);
    report::write_duplication_json_file(&result.report, &mut ctx);
    let report_code = report::print_duplication_report(&result.report, &ctx, result.config.output);
    if report_code != ExitCode::SUCCESS {
        return report_code;
    }

    // Standalone and combined output share this gate so both enforce `--threshold` (#2009).
    let exceeded = result
        .threshold
        .filter(|&limit| exceeds_threshold(limit, result.report.stats.duplication_percentage));
    let threshold_exceeded = exceeded.is_some();
    if let Some(limit) = exceeded {
        eprintln!(
            "Duplication ({:.1}%) exceeds threshold ({:.1}%)",
            result.report.stats.duplication_percentage, limit
        );
    }

    // Evaluated even when the threshold gate already failed. The duplication
    // percentage is printed in the report, a stale baseline is not, so
    // returning on the threshold first would exit 1 without a word about the
    // baseline the user explicitly gated on.
    let stale_baseline_failed = crate::baseline_gate::gate_failed(
        result.baseline_staleness.as_ref(),
        result
            .flags
            .contains(DuplicationResultFlags::FAIL_ON_STALE_BASELINE),
        fallow_engine::baseline::BaselineKind::Duplication,
        &result.config.root,
    );

    let code = [
        analysis::duplication_findings_exit_code(result),
        crate::exit_codes::gate_failed_exit_code(
            fallow_output::GateName::DuplicationThreshold,
            threshold_exceeded,
        ),
        crate::exit_codes::gate_failed_exit_code(
            fallow_output::GateName::StaleBaseline,
            stale_baseline_failed,
        ),
    ]
    .into_iter()
    .max()
    .unwrap_or(0);
    // Only the standalone command owns its exit code. `audit` owns its own,
    // and the bare run prints one line for all its sections.
    if matches!(input.opt_out_scope, DuplicationOptOutScope::Subcommand) {
        crate::gates::print_exit_reason(&crate::gates::ExitReason {
            gates: ctx.gate_outcomes.as_ref(),
            code,
            fail_on_findings: result
                .flags
                .contains(DuplicationResultFlags::FAIL_ON_FINDINGS),
            quiet,
            output: result.config.output,
            // The threshold line above prints in every mode.
            own_lines: &[fallow_output::GateName::DuplicationThreshold],
        });
    }
    crate::exit_codes::run_exit_code([code])
}

fn duplication_report_flags(input: &DuplicationResultGroupingInput<'_>) -> ReportContextFlags {
    fallow_types::flag_set!(ReportContextFlags {
        QUIET: input.flags.contains(DuplicationRenderFlags::QUIET),
        EXPLAIN: input.flags.contains(DuplicationRenderFlags::EXPLAIN),
        SUMMARY: input.flags.contains(DuplicationRenderFlags::SUMMARY),
        SUMMARY_HEADING: input
            .flags
            .contains(DuplicationRenderFlags::SUMMARY_HEADING),
        SHOW_EXPLAIN_TIP: input
            .flags
            .contains(DuplicationRenderFlags::SHOW_EXPLAIN_TIP),
        INCLUDE_FRAGMENTS: input
            .result
            .flags
            .contains(DuplicationResultFlags::INCLUDE_FRAGMENTS),
    })
}

/// Keep the hint on its own line so the count fits in 80 columns.
fn default_ignore_note_lines(skips: &DefaultIgnoreSkips, explain: bool) -> Vec<String> {
    if skips.total == 0 {
        return Vec::new();
    }

    let total = skips.total;
    let noun = if total == 1 { "file" } else { "files" };
    if !explain {
        return vec![
            format!("note: skipped {total} {noun} matching default duplication ignores"),
            "  (--explain-skipped for the list)".to_string(),
        ];
    }

    let mut lines = vec![format!(
        "note: skipped {total} {noun} matching default duplication ignores:"
    )];
    lines.extend(
        skips
            .by_pattern
            .iter()
            .map(|entry| format!("  {:>5}  {}", entry.count, entry.pattern)),
    );
    lines
}

pub fn print_default_ignore_note(result: &DuplicationResult, quiet: bool) {
    if quiet
        || !matches!(
            result.config.output,
            OutputFormat::Human
                | OutputFormat::Markdown
                | OutputFormat::PrCommentGithub
                | OutputFormat::PrCommentGitlab
                | OutputFormat::ReviewGithub
                | OutputFormat::ReviewGitlab
        )
    {
        return;
    }

    for line in default_ignore_note_lines(
        &result.default_ignore_skips,
        result
            .flags
            .contains(DuplicationResultFlags::EXPLAIN_SKIPPED),
    ) {
        eprintln!("{line}");
    }
}

/// Put the threshold on its own line to leave room for large counts.
fn min_occurrences_note_lines(
    hidden: usize,
    min: usize,
    scope: DuplicationOptOutScope,
) -> Vec<String> {
    if hidden == 0 {
        return Vec::new();
    }
    let noun = if hidden == 1 { "group" } else { "groups" };
    vec![
        format!("note: hid {hidden} clone {noun} below minOccurrences"),
        format!(
            "  (lower {} from {min} to see them)",
            scope.min_occurrences_control()
        ),
    ]
}

/// Emit the `minOccurrences` note for `fallow audit`, whose clean-duplication
/// path returns before the shared renderer that would otherwise print it.
pub fn print_audit_min_occurrences_note(result: &DuplicationResult, quiet: bool) {
    print_min_occurrences_note(result, quiet, DuplicationOptOutScope::Config);
}

/// Emit a stderr note when `minOccurrences` hid clone groups. Human-format
/// only, so machine readers (JSON, SARIF, CodeClimate) never see decorative
/// stderr noise; consumers read `stats.cloneGroupsBelowMinOccurrences`
/// directly from the JSON envelope instead.
fn print_min_occurrences_note(
    result: &DuplicationResult,
    quiet: bool,
    scope: DuplicationOptOutScope,
) {
    if quiet
        || !matches!(
            result.config.output,
            OutputFormat::Human
                | OutputFormat::Markdown
                | OutputFormat::PrCommentGithub
                | OutputFormat::PrCommentGitlab
                | OutputFormat::ReviewGithub
                | OutputFormat::ReviewGitlab
        )
    {
        return;
    }

    for line in min_occurrences_note_lines(
        result.report.stats.clone_groups_below_min_occurrences,
        result.min_occurrences,
        scope,
    ) {
        eprintln!("{line}");
    }
    analysis::print_test_minimum_note(&result.report.stats);
}

/// The reviewed-clones note lines: how many groups `duplication.ignoredClones`
/// hid, then the config key and how to resurface one.
///
/// The key and its instruction moved onto their own line because the inline
/// clause rendered at 96 columns for a single hidden group and grew with an
/// unbounded hidden count.
fn reviewed_clones_note_lines(hidden: usize) -> Vec<String> {
    if hidden == 0 {
        return Vec::new();
    }
    let noun = if hidden == 1 { "group" } else { "groups" };
    vec![
        format!("note: hid {hidden} reviewed clone {noun}"),
        "  (duplication.ignoredClones: remove a key to review it again)".to_string(),
    ]
}

fn print_reviewed_clones_note(result: &DuplicationResult, quiet: bool) {
    if quiet || !matches!(result.config.output, OutputFormat::Human) {
        return;
    }
    for line in reviewed_clones_note_lines(result.report.stats.clone_groups_ignored) {
        eprintln!("{line}");
    }
}

/// The incomplete-near-miss warning lines: the caveat, what was dropped, then
/// the narrowing route.
///
/// Three lines rather than one because the inline sentence rendered at 148
/// columns for a single skipped comparison, the widest human line this module
/// emitted, and the skipped count is unbounded.
fn near_candidates_skipped_note_lines(skipped: usize) -> Vec<String> {
    if skipped == 0 {
        return Vec::new();
    }
    let noun = if skipped == 1 {
        "comparison"
    } else {
        "comparisons"
    };
    vec![
        "warning: near-miss results may be incomplete".to_string(),
        format!("  skipped {skipped} candidate {noun} to stay within work limits"),
        "  (narrow with --workspace or --changed-since)".to_string(),
    ]
}

fn print_near_candidates_skipped_note(result: &DuplicationResult, quiet: bool) {
    if quiet || !matches!(result.config.output, OutputFormat::Human) {
        return;
    }
    for line in near_candidates_skipped_note_lines(result.report.stats.near_candidates_skipped) {
        eprintln!("{line}");
    }
}

/// Which spelling of the duplication opt-outs the printing mode honors.
///
/// The settings available for the duplication note in each command.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DuplicationOptOutScope {
    /// `fallow duplication`, where the opt-outs are subcommand-scoped flags.
    Subcommand,
    Config,
}

impl DuplicationOptOutScope {
    /// The module-wiring opt-out this mode honors.
    const fn ignore_imports_opt_out(self) -> &'static str {
        match self {
            Self::Subcommand => "--no-ignore-imports",
            Self::Config => "duplication.ignoreImports: false",
        }
    }

    /// The `minOccurrences` control this mode honors.
    const fn min_occurrences_control(self) -> &'static str {
        match self {
            Self::Subcommand => "--min-occurrences",
            Self::Config => "duplication.minOccurrences",
        }
    }
}

/// The module-wiring note lines: what clone detection left out, then the
/// opt-out the mode doing the printing honors.
///
/// The opt-out sits on its own line the way `default_ignore_note_lines` puts
/// its route there: the combined spelling renders at 82 columns inline, so a
/// single-line note would hold under 80 in one mode and not the other.
fn ignore_imports_note_lines(scope: DuplicationOptOutScope) -> Vec<String> {
    vec![
        "note: module wiring excluded from clones".to_string(),
        format!("  ({} to include it)", scope.ignore_imports_opt_out()),
    ]
}

/// Emit a stderr note when module wiring was excluded from clone detection.
/// Human-format only, so machine readers never see decorative stderr noise.
/// Fires only when clone groups were reported, so a clean run stays quiet; it
/// tells users the report excludes a category and how to opt back in.
fn print_ignore_imports_note(
    result: &DuplicationResult,
    quiet: bool,
    scope: DuplicationOptOutScope,
) {
    if quiet
        || !result
            .flags
            .contains(DuplicationResultFlags::IGNORE_IMPORTS)
        || result.report.clone_groups.is_empty()
        || !matches!(
            result.config.output,
            OutputFormat::Human
                | OutputFormat::Markdown
                | OutputFormat::PrCommentGithub
                | OutputFormat::PrCommentGitlab
                | OutputFormat::ReviewGithub
                | OutputFormat::ReviewGitlab
        )
    {
        return;
    }

    for line in ignore_imports_note_lines(scope) {
        eprintln!("{line}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::baseline::{DuplicationBaselineData, filter_new_clone_groups, recompute_stats};
    use crate::report::ci::diff_filter::DiffIndex;
    use fallow_config::{DetectionMode, DuplicationConfig, NormalizationConfig};
    use fallow_engine::changed_files::filter_duplication_by_changed_files as filter_by_changed_files;
    use fallow_engine::diff_scope::filter_duplication_by_diff as filter_by_diff;
    use fallow_engine::duplication::filter_to_workspaces as filter_by_workspaces;
    use fallow_types::duplication::{
        CloneGroup, CloneInstance, DefaultIgnoreSkipCount, DuplicationReport, DuplicationStats,
    };
    use std::path::{Path, PathBuf};

    fn instance(file: &str, start: usize, end: usize) -> CloneInstance {
        CloneInstance {
            file: PathBuf::from(file),
            start_line: start,
            end_line: end,
            fragment: format!("const cloneBody = {file:?};"),
            ..Default::default()
        }
    }

    fn make_group(instances: Vec<CloneInstance>, tokens: usize, lines: usize) -> CloneGroup {
        CloneGroup {
            instances,
            token_count: tokens,
            line_count: lines,
            ..Default::default()
        }
    }

    fn make_report(
        groups: Vec<CloneGroup>,
        total_files: usize,
        total_lines: usize,
    ) -> DuplicationReport {
        let clone_instances: usize = groups.iter().map(|g| g.instances.len()).sum();
        let group_count = groups.len();
        DuplicationReport {
            clone_groups: groups,
            stats: DuplicationStats {
                total_files,
                files_with_clones: 0,
                total_lines,
                duplicated_lines: 0,
                total_tokens: 0,
                duplicated_tokens: 0,
                clone_groups: group_count,
                clone_families: 0,
                clone_instances,
                duplication_percentage: 0.0,
                ..Default::default()
            },
            ..Default::default()
        }
    }

    /// A `DuplicationOptions` with the command-default scalars (`min_tokens=50`,
    /// `min_lines=5`, `threshold=0.0`) as override values. A test of the config
    /// fallback sets the scalars to `None` before `build_duplication_config`. The
    /// run is a run of the crate directory: these tests read only the options.
    fn default_opts_for_config(root: &Path, mode: DuplicationMode) -> DuplicationOptions<'_> {
        DuplicationOptions {
            root,
            output: OutputFormat::Human,
            json_style: crate::json_style::JsonStyle::Compact,
            flags: fallow_types::flag_set!(DuplicationFlags {
                NO_CACHE: true,
                QUIET: true,
                USE_SHARED_DIFF_INDEX: true,
                INCLUDE_FRAGMENTS: true,
            }),
            overrides: DuplicationOverrides {
                mode: Some(mode),
                min_tokens: Some(50),
                min_lines: Some(5),
                min_occurrences: Some(2),
                threshold: Some(0.0),
                ..DuplicationOverrides::default()
            },
            top: None,
            baseline_path: None,
            save_baseline_path: None,
            run: crate::cli_production::runnable(
                crate::cli_production::test_run(
                    &crate::cli_production::crate_dir(),
                    fallow_config::CommandKind::Duplication,
                    OutputFormat::Human,
                ),
                fallow_config::PlannedAnalysis::Duplication,
            )
            .expect("a duplication run selects the duplication analysis"),
            trace: None,
            changed_since: None,
            diff_index: None,
            changed_files: None,
            change_scope_owner: ChangeScopeOwner::Run,
            workspace: None,
            changed_workspaces: None,
            group_by: None,
            scope: None,
        }
    }

    #[test]
    fn top_with_group_by_is_refused_as_invalid_input() {
        let root = Path::new("/project");
        let mut opts = default_opts_for_config(root, DuplicationMode::Exact);
        opts.top = Some(1);
        opts.group_by = Some(crate::GroupBy::Directory);

        let code = validate_duplication_flag_combination(&opts)
            .expect_err("--top with --group-by must be refused");

        assert_eq!(code, crate::exit_codes::exit_invalid_input());
        assert!(
            TOP_WITH_GROUP_BY_MESSAGE.contains("--top")
                && TOP_WITH_GROUP_BY_MESSAGE.contains("--group-by"),
            "the refusal must name both flags"
        );
        assert!(
            TOP_WITH_GROUP_BY_HINT.contains("per-bucket stats"),
            "the hint must say why the pair cannot be served"
        );
        assert!(
            TOP_WITH_GROUP_BY_MESSAGE.len() < 60,
            "the actionable half must fit one terminal line: {} chars",
            TOP_WITH_GROUP_BY_MESSAGE.len()
        );
    }

    #[test]
    fn either_flag_on_its_own_is_accepted() {
        let root = Path::new("/project");
        let mut top_only = default_opts_for_config(root, DuplicationMode::Exact);
        top_only.top = Some(1);
        assert!(validate_duplication_flag_combination(&top_only).is_ok());

        let mut grouped_only = default_opts_for_config(root, DuplicationMode::Exact);
        grouped_only.group_by = Some(crate::GroupBy::Directory);
        assert!(validate_duplication_flag_combination(&grouped_only).is_ok());

        let neither = default_opts_for_config(root, DuplicationMode::Exact);
        assert!(validate_duplication_flag_combination(&neither).is_ok());
    }

    #[test]
    fn parse_trace_spec_valid() {
        let (file, line) = parse_trace_spec("src/utils.ts:42").unwrap();
        assert_eq!(file, "src/utils.ts");
        assert_eq!(line, 42);
    }

    #[test]
    fn reviewed_clones_note_pluralizes_and_explains_resurfacing() {
        assert_eq!(
            reviewed_clones_note_lines(1),
            vec![
                "note: hid 1 reviewed clone group".to_string(),
                "  (duplication.ignoredClones: remove a key to review it again)".to_string(),
            ]
        );
        assert_eq!(
            reviewed_clones_note_lines(2)[0],
            "note: hid 2 reviewed clone groups"
        );
        assert!(reviewed_clones_note_lines(0).is_empty());
    }

    #[test]
    fn min_occurrences_note_names_the_control_the_printing_mode_honors() {
        assert_eq!(
            min_occurrences_note_lines(3, 2, DuplicationOptOutScope::Subcommand),
            vec![
                "note: hid 3 clone groups below minOccurrences".to_string(),
                "  (lower --min-occurrences from 2 to see them)".to_string(),
            ]
        );
        assert_eq!(
            min_occurrences_note_lines(3, 2, DuplicationOptOutScope::Config)[1],
            "  (lower duplication.minOccurrences from 2 to see them)"
        );
        assert_eq!(
            min_occurrences_note_lines(1, 5, DuplicationOptOutScope::Subcommand)[0],
            "note: hid 1 clone group below minOccurrences"
        );
        assert!(min_occurrences_note_lines(0, 2, DuplicationOptOutScope::Subcommand).is_empty());
    }

    #[test]
    fn default_ignore_note_pins_its_wording_in_both_branches() {
        let skips = DefaultIgnoreSkips {
            total: 1234,
            by_pattern: vec![DefaultIgnoreSkipCount {
                pattern: "**/storybook-static/**",
                count: 1234,
            }],
        };

        let lines = default_ignore_note_lines(&skips, false);
        assert_eq!(
            lines,
            vec![
                "note: skipped 1234 files matching default duplication ignores".to_string(),
                "  (--explain-skipped for the list)".to_string(),
            ]
        );

        let explained = default_ignore_note_lines(&skips, true);
        assert_eq!(
            explained[0],
            format!("{}:", lines[0]),
            "both branches open with the same clause, so only the tail differs"
        );
        assert_eq!(explained[1], "   1234  **/storybook-static/**");
    }

    #[test]
    fn default_ignore_note_is_singular_for_one_file_and_silent_for_none() {
        assert!(default_ignore_note_lines(&DefaultIgnoreSkips::default(), false).is_empty());
        assert!(default_ignore_note_lines(&DefaultIgnoreSkips::default(), true).is_empty());

        let one = DefaultIgnoreSkips {
            total: 1,
            by_pattern: vec![DefaultIgnoreSkipCount {
                pattern: "**/*.test.*",
                count: 1,
            }],
        };
        assert_eq!(
            default_ignore_note_lines(&one, false)[0],
            "note: skipped 1 file matching default duplication ignores"
        );
    }

    #[test]
    fn ignore_imports_note_names_the_opt_out_the_printing_mode_honors() {
        assert_eq!(
            ignore_imports_note_lines(DuplicationOptOutScope::Subcommand),
            vec![
                "note: module wiring excluded from clones".to_string(),
                "  (--no-ignore-imports to include it)".to_string(),
            ]
        );
        assert_eq!(
            ignore_imports_note_lines(DuplicationOptOutScope::Config),
            vec![
                "note: module wiring excluded from clones".to_string(),
                "  (duplication.ignoreImports: false to include it)".to_string(),
            ]
        );

        assert!(
            !DuplicationOptOutScope::Config
                .ignore_imports_opt_out()
                .starts_with('-'),
            "audit's opt-out is a config key, not a flag"
        );
    }

    #[test]
    fn near_candidates_skipped_note_pluralizes_and_gives_next_step() {
        assert_eq!(
            near_candidates_skipped_note_lines(1),
            vec![
                "warning: near-miss results may be incomplete".to_string(),
                "  skipped 1 candidate comparison to stay within work limits".to_string(),
                "  (narrow with --workspace or --changed-since)".to_string(),
            ]
        );
        assert_eq!(
            near_candidates_skipped_note_lines(2)[1],
            "  skipped 2 candidate comparisons to stay within work limits"
        );
        assert!(near_candidates_skipped_note_lines(0).is_empty());
    }

    #[test]
    fn parse_trace_spec_windows_path_with_drive() {
        let (file, line) = parse_trace_spec("C:\\path\\file.ts:10").unwrap();
        assert_eq!(file, "C:\\path\\file.ts");
        assert_eq!(line, 10);
    }

    #[test]
    fn parse_trace_spec_no_colon() {
        let err = parse_trace_spec("src/utils.ts").unwrap_err();
        assert!(
            err.contains("FILE:LINE"),
            "error should mention FILE:LINE format"
        );
    }

    #[test]
    fn parse_trace_spec_line_zero() {
        let err = parse_trace_spec("src/utils.ts:0").unwrap_err();
        assert!(err.contains("positive integer"));
    }

    #[test]
    fn parse_trace_spec_non_numeric_line() {
        let err = parse_trace_spec("src/utils.ts:abc").unwrap_err();
        assert!(err.contains("positive integer"));
    }

    #[test]
    fn threshold_zero_rejects_positive_duplication() {
        assert!(exceeds_threshold(0.0, 100.0));
    }

    #[test]
    fn threshold_exceeded() {
        assert!(exceeds_threshold(5.0, 10.0));
    }

    #[test]
    fn threshold_exactly_at_boundary() {
        assert!(!exceeds_threshold(5.0, 5.0));
    }

    #[test]
    fn apply_top_keeps_the_most_duplicated_groups() {
        let groups = vec![
            make_group(vec![instance("z-most.ts", 1, 10); 33], 50, 10),
            make_group(vec![instance("y-mid.ts", 1, 10); 8], 50, 10),
            make_group(vec![instance("a-pair.ts", 1, 10); 2], 50, 10),
            make_group(vec![instance("m-triple.ts", 1, 10); 3], 50, 10),
            make_group(vec![instance("b-pair.ts", 1, 10); 2], 50, 10),
        ];
        let mut report = make_report(groups, 5, 100);
        report.sort();

        apply_top(&mut report, 3, Path::new("/project"));

        let kept_sizes: Vec<usize> = report
            .clone_groups
            .iter()
            .map(|g| g.instances.len())
            .collect();
        assert_eq!(
            kept_sizes.iter().sum::<usize>(),
            33 + 8 + 3,
            "top 3 should keep the 33/8/3-instance groups, not the 2-instance pairs"
        );
        assert!(
            kept_sizes.contains(&33),
            "33-instance group must be kept (was alphabetically last under path-sort)"
        );
        assert!(
            !kept_sizes.contains(&2),
            "2-instance pairs must be dropped by top-3"
        );
    }

    #[test]
    fn apply_top_prefers_spread_when_base_scores_match() {
        let groups = vec![
            make_group(
                vec![
                    instance("/project/src/a.ts", 1, 10),
                    instance("/project/src/b.ts", 1, 10),
                ],
                100,
                10,
            ),
            make_group(
                vec![
                    instance("/project/packages/a/a.ts", 1, 10),
                    instance("/project/packages/b/b.ts", 1, 10),
                ],
                100,
                10,
            ),
        ];
        let mut report = make_report(groups, 4, 100);

        apply_top(&mut report, 1, Path::new("/project"));

        assert_eq!(report.clone_groups.len(), 1);
        assert_eq!(report.clone_groups[0].spread(), 2);
    }

    #[test]
    fn apply_top_tiebreaks_by_line_count_desc() {
        let groups = vec![
            make_group(vec![instance("a.ts", 1, 10); 3], 50, 10),
            make_group(vec![instance("b.ts", 1, 60); 3], 200, 60),
            make_group(vec![instance("c.ts", 1, 30); 3], 100, 30),
        ];
        let mut report = make_report(groups, 3, 100);
        report.sort();

        apply_top(&mut report, 2, Path::new("/project"));

        let kept_lines: Vec<usize> = report.clone_groups.iter().map(|g| g.line_count).collect();
        assert_eq!(
            kept_lines.iter().sum::<usize>(),
            60 + 30,
            "with equal instance count, top 2 must keep the 60-line and 30-line groups"
        );
    }

    #[test]
    fn apply_top_keeps_all_four_stats_on_the_measured_corpus() {
        let groups = vec![
            make_group(vec![instance("a.ts", 1, 10); 5], 50, 10),
            make_group(vec![instance("b.ts", 1, 10); 3], 50, 10),
            make_group(vec![instance("c.ts", 1, 10); 2], 50, 10),
            make_group(vec![instance("d.ts", 1, 10); 2], 50, 10),
        ];
        let mut report = make_report(groups, 4, 100);
        report.stats.files_with_clones = 4;
        report.stats.duplication_percentage = 4.7268;
        report.sort();

        apply_top(&mut report, 1, Path::new("/project"));

        assert_eq!(report.clone_groups.len(), 1, "kept exactly one group");
        assert_eq!(
            report.clone_groups[0].instances.len(),
            5,
            "kept group is the 5-instance group"
        );
        assert_eq!(
            report.stats.clone_groups, 4,
            "stats.clone_groups stays on the corpus the run measured"
        );
        assert_eq!(
            report.stats.clone_instances, 12,
            "stats.clone_instances stays on the corpus the run measured"
        );
        assert_eq!(
            report.stats.files_with_clones, 4,
            "files_with_clones was never truncated and must stay corpus-wide"
        );
        assert!(
            (report.stats.duplication_percentage - 4.7268).abs() < f64::EPSILON,
            "duplication_percentage was never truncated and must stay corpus-wide"
        );
        assert_eq!(report.clone_groups_shown(), 1);
        assert_eq!(report.clone_groups_omitted(), 3);
    }

    /// `--top` rebuilds the families from the groups that survive the cap, so
    /// `clone_families[]` narrows exactly like `clone_groups[]`. The corpus
    /// family count has to survive that rebuild or the drop is unrecoverable:
    /// a consumer reading the array alone cannot tell three families from a
    /// project with three from a project with a hundred and sixty.
    #[test]
    fn apply_top_keeps_the_family_count_on_the_measured_corpus() {
        let groups = vec![
            make_group(
                vec![instance("a.ts", 1, 10), instance("b.ts", 1, 10)],
                50,
                10,
            ),
            make_group(
                vec![instance("a.ts", 30, 40), instance("b.ts", 30, 40)],
                50,
                10,
            ),
            make_group(
                vec![instance("c.ts", 1, 10), instance("d.ts", 1, 10)],
                40,
                8,
            ),
            make_group(
                vec![instance("c.ts", 30, 40), instance("d.ts", 30, 40)],
                40,
                8,
            ),
        ];
        let root = Path::new("/project");
        let mut report = make_report(groups, 4, 100);
        fallow_engine::duplication::refresh_clone_families(&mut report, root);
        report.stats.clone_families = report.clone_families.len();
        assert_eq!(
            report.clone_families.len(),
            2,
            "the two file pairs must build two families"
        );

        apply_top(&mut report, 1, root);

        assert_eq!(
            report.stats.clone_families, 2,
            "stats.clone_families stays on the corpus the run measured"
        );
        assert_eq!(report.clone_families_shown(), report.clone_families.len());
        assert_eq!(
            report.clone_families_shown() + report.clone_families_omitted(),
            report.stats.clone_families,
            "shown plus omitted must reconstruct the corpus family count"
        );
        assert!(
            report.clone_families_omitted() > 0,
            "top 1 keeps one file pair, so it must withhold the other family"
        );
    }

    #[test]
    fn untruncated_report_omits_nothing() {
        let groups = vec![
            make_group(vec![instance("a.ts", 1, 10); 5], 50, 10),
            make_group(vec![instance("b.ts", 1, 10); 3], 50, 10),
        ];
        let report = make_report(groups, 2, 100);

        assert_eq!(report.clone_groups_shown(), 2);
        assert_eq!(report.clone_groups_omitted(), 0);
        assert_eq!(report.clone_families_omitted(), 0);
    }

    #[test]
    fn build_config_maps_all_modes() {
        let root = PathBuf::from("/project");
        let toml = DuplicationConfig::default();
        for (cli_mode, expected) in [
            (DuplicationMode::Exact, DetectionMode::Exact),
            (DuplicationMode::Structural, DetectionMode::Structural),
            (DuplicationMode::Weak, DetectionMode::Weak),
            (DuplicationMode::Loose, DetectionMode::Loose),
        ] {
            let opts = default_opts_for_config(&root, cli_mode);
            let config = build_duplication_config(&opts, &toml);
            assert_eq!(config.mode, expected);
        }
    }

    #[test]
    fn build_config_always_enabled() {
        let root = PathBuf::from("/project");
        let opts = default_opts_for_config(&root, DuplicationMode::Exact);
        let toml = DuplicationConfig {
            enabled: false,
            ..DuplicationConfig::default()
        };
        let config = build_duplication_config(&opts, &toml);
        assert!(config.enabled);
    }

    #[test]
    fn build_config_merges_near_and_preserves_reviewed_clones() {
        let root = PathBuf::from("/project");
        let opts = default_opts_for_config(&root, DuplicationMode::Exact);
        let toml = DuplicationConfig {
            near: true,
            ignored_clones: vec!["dup:12345678:2".to_string()],
            ..DuplicationConfig::default()
        };

        let config = build_duplication_config(&opts, &toml);

        assert!(config.near);
        assert_eq!(config.ignored_clones, toml.ignored_clones);
    }

    #[test]
    fn build_config_cross_language_cli_true_overrides_toml_false() {
        let root = PathBuf::from("/project");
        let mut opts = default_opts_for_config(&root, DuplicationMode::Exact);
        opts.overrides.cross_language = true;
        let toml = DuplicationConfig::default(); // cross_language = false
        let config = build_duplication_config(&opts, &toml);
        assert!(config.cross_language);
    }

    #[test]
    fn build_config_cross_language_toml_true_with_cli_false() {
        let root = PathBuf::from("/project");
        let opts = default_opts_for_config(&root, DuplicationMode::Exact); // cross_language = false
        let toml = DuplicationConfig {
            cross_language: true,
            ..DuplicationConfig::default()
        };
        let config = build_duplication_config(&opts, &toml);
        assert!(config.cross_language);
    }

    #[test]
    fn build_config_cross_language_both_false() {
        let root = PathBuf::from("/project");
        let opts = default_opts_for_config(&root, DuplicationMode::Exact);
        let toml = DuplicationConfig::default();
        let config = build_duplication_config(&opts, &toml);
        assert!(!config.cross_language);
    }

    #[test]
    fn build_config_inherits_ignore_from_toml() {
        let root = PathBuf::from("/project");
        let opts = default_opts_for_config(&root, DuplicationMode::Exact);
        let toml = DuplicationConfig {
            ignore: vec!["**/*.generated.ts".to_string()],
            ..DuplicationConfig::default()
        };
        let config = build_duplication_config(&opts, &toml);
        assert_eq!(config.ignore, vec!["**/*.generated.ts"]);
    }

    #[test]
    fn build_config_inherits_normalization_from_toml() {
        let root = PathBuf::from("/project");
        let opts = default_opts_for_config(&root, DuplicationMode::Exact);
        let toml = DuplicationConfig {
            normalization: NormalizationConfig {
                ignore_identifiers: Some(true),
                ignore_numeric_values: Some(false),
                ..NormalizationConfig::default()
            },
            ..DuplicationConfig::default()
        };
        let config = build_duplication_config(&opts, &toml);
        assert_eq!(config.normalization.ignore_identifiers, Some(true));
        assert!(config.normalization.ignore_string_values.is_none());
        assert_eq!(config.normalization.ignore_numeric_values, Some(false));
    }

    #[test]
    fn build_config_uses_cli_min_tokens_and_lines() {
        let root = PathBuf::from("/project");
        let mut opts = default_opts_for_config(&root, DuplicationMode::Exact);
        opts.overrides.min_tokens = Some(100);
        opts.overrides.min_lines = Some(10);
        let toml = DuplicationConfig::default();
        let config = build_duplication_config(&opts, &toml);
        assert_eq!(config.min_tokens, 100);
        assert_eq!(config.min_lines, 10);
    }

    #[test]
    fn build_config_uses_cli_threshold() {
        let root = PathBuf::from("/project");
        let mut opts = default_opts_for_config(&root, DuplicationMode::Exact);
        opts.overrides.threshold = Some(7.5);
        let toml = DuplicationConfig::default();
        let config = build_duplication_config(&opts, &toml);
        assert!((config.threshold.unwrap() - 7.5).abs() < f64::EPSILON);
    }

    #[test]
    fn build_config_falls_back_to_toml_min_lines_when_cli_unset() {
        let root = PathBuf::from("/project");
        let mut opts = default_opts_for_config(&root, DuplicationMode::Exact);
        opts.overrides.min_lines = None;
        let toml = DuplicationConfig {
            min_lines: 8,
            ..DuplicationConfig::default()
        };
        let config = build_duplication_config(&opts, &toml);
        assert_eq!(
            config.min_lines, 8,
            "config minLines must win when --min-lines is omitted"
        );
    }

    #[test]
    fn build_config_falls_back_to_toml_min_tokens_when_cli_unset() {
        let root = PathBuf::from("/project");
        let mut opts = default_opts_for_config(&root, DuplicationMode::Exact);
        opts.overrides.min_tokens = None;
        let toml = DuplicationConfig {
            min_tokens: 200,
            ..DuplicationConfig::default()
        };
        let config = build_duplication_config(&opts, &toml);
        assert_eq!(
            config.min_tokens, 200,
            "config minTokens must win when --min-tokens is omitted"
        );
    }

    #[test]
    fn build_config_falls_back_to_toml_threshold_when_cli_unset() {
        let root = PathBuf::from("/project");
        let mut opts = default_opts_for_config(&root, DuplicationMode::Exact);
        opts.overrides.threshold = None;
        let toml = DuplicationConfig {
            threshold: Some(12.5),
            ..DuplicationConfig::default()
        };
        let config = build_duplication_config(&opts, &toml);
        assert!(
            (config.threshold.unwrap() - 12.5).abs() < f64::EPSILON,
            "config threshold must win when --threshold is omitted"
        );
    }

    #[test]
    fn build_config_falls_back_to_toml_mode_when_cli_unset() {
        let root = PathBuf::from("/project");
        let mut opts = default_opts_for_config(&root, DuplicationMode::Exact);
        opts.overrides.mode = None;
        let toml = DuplicationConfig {
            mode: fallow_config::DetectionMode::Exact,
            ..DuplicationConfig::default()
        };
        let config = build_duplication_config(&opts, &toml);
        assert!(
            matches!(config.mode, fallow_config::DetectionMode::Exact),
            "config mode must win when --mode is omitted"
        );
    }

    #[test]
    fn build_config_cli_min_lines_overrides_toml() {
        let root = PathBuf::from("/project");
        let mut opts = default_opts_for_config(&root, DuplicationMode::Exact);
        opts.overrides.min_lines = Some(3);
        let toml = DuplicationConfig {
            min_lines: 8,
            ..DuplicationConfig::default()
        };
        let config = build_duplication_config(&opts, &toml);
        assert_eq!(
            config.min_lines, 3,
            "explicit --min-lines must override config minLines"
        );
    }

    #[test]
    fn build_config_skip_local_or_merges_with_toml() {
        let root = PathBuf::from("/project");
        let opts = default_opts_for_config(&root, DuplicationMode::Exact);
        let toml = DuplicationConfig {
            skip_local: true,
            ..DuplicationConfig::default()
        };
        let config = build_duplication_config(&opts, &toml);
        assert!(
            config.skip_local,
            "config skipLocal=true must win even when --skip-local is omitted"
        );
    }

    #[test]
    fn build_config_ignore_imports_cli_none_defers_to_config_default_true() {
        // No CLI override: the config default (now true) flows through.
        let root = PathBuf::from("/project");
        let opts = default_opts_for_config(&root, DuplicationMode::Exact);
        let toml = DuplicationConfig::default();
        let config = build_duplication_config(&opts, &toml);
        assert!(config.ignore_imports);
    }

    #[test]
    fn build_config_ignore_imports_cli_opt_out_overrides_config_true() {
        // `--no-ignore-imports` (Some(false)) wins over a config `ignoreImports: true`.
        let root = PathBuf::from("/project");
        let mut opts = default_opts_for_config(&root, DuplicationMode::Exact);
        opts.overrides.ignore_imports = Some(false);
        let toml = DuplicationConfig {
            ignore_imports: true,
            ..DuplicationConfig::default()
        };
        let config = build_duplication_config(&opts, &toml);
        assert!(!config.ignore_imports, "CLI opt-out must win over config");
    }

    #[test]
    fn build_config_ignore_imports_cli_opt_in_overrides_config_false() {
        // `--ignore-imports` (Some(true)) wins over a config `ignoreImports: false`.
        let root = PathBuf::from("/project");
        let mut opts = default_opts_for_config(&root, DuplicationMode::Exact);
        opts.overrides.ignore_imports = Some(true);
        let toml = DuplicationConfig {
            ignore_imports: false,
            ..DuplicationConfig::default()
        };
        let config = build_duplication_config(&opts, &toml);
        assert!(config.ignore_imports, "CLI opt-in must win over config");
    }

    #[test]
    fn build_config_ignore_symlinks_cli_overrides_config_both_ways() {
        let root = PathBuf::from("/project");
        let mut opts = default_opts_for_config(&root, DuplicationMode::Exact);
        let config_on = DuplicationConfig {
            ignore_symlinks: true,
            ..DuplicationConfig::default()
        };
        assert!(build_duplication_config(&opts, &config_on).ignore_symlinks);
        assert!(build_duplication_config(&opts, &DuplicationConfig::default()).ignore_symlinks);

        opts.overrides.ignore_symlinks = Some(false);
        assert!(
            !build_duplication_config(&opts, &config_on).ignore_symlinks,
            "--no-ignore-symlinks must win over config"
        );
        opts.overrides.ignore_symlinks = Some(true);
        assert!(
            build_duplication_config(&opts, &DuplicationConfig::default()).ignore_symlinks,
            "--ignore-symlinks must win over config"
        );
    }

    #[test]
    fn baseline_save_load_round_trip() {
        let root = Path::new("/project");
        let group = make_group(
            vec![
                instance("/project/src/a.ts", 1, 10),
                instance("/project/src/b.ts", 1, 10),
            ],
            50,
            10,
        );
        let report = make_report(vec![group], 10, 1000);
        let baseline = DuplicationBaselineData::from_report(&report, root);

        let json = serde_json::to_string_pretty(&baseline).unwrap();
        let loaded: DuplicationBaselineData = serde_json::from_str(&json).unwrap();
        assert_eq!(loaded.entry_count(), baseline.entry_count());
    }

    #[test]
    fn baseline_filters_matching_groups_completely() {
        let root = Path::new("/project");
        let group = make_group(
            vec![
                instance("/project/src/a.ts", 1, 10),
                instance("/project/src/b.ts", 1, 10),
            ],
            50,
            10,
        );
        let report = make_report(vec![group], 10, 1000);
        let baseline = DuplicationBaselineData::from_report(&report, root);

        let filtered = filter_new_clone_groups(report, &baseline, root);
        assert!(filtered.clone_groups.is_empty());
        assert_eq!(filtered.stats.clone_groups, 0);
        assert_eq!(filtered.stats.clone_instances, 0);
    }

    #[test]
    fn baseline_keeps_groups_not_in_baseline() {
        let root = Path::new("/project");
        let old_group = make_group(
            vec![
                instance("/project/src/a.ts", 1, 10),
                instance("/project/src/b.ts", 1, 10),
            ],
            50,
            10,
        );
        let new_group = make_group(
            vec![
                instance("/project/src/c.ts", 20, 30),
                instance("/project/src/d.ts", 20, 30),
            ],
            60,
            11,
        );

        let baseline_report = make_report(vec![old_group.clone()], 10, 1000);
        let baseline = DuplicationBaselineData::from_report(&baseline_report, root);

        let report = make_report(vec![old_group, new_group], 10, 1000);
        let filtered = filter_new_clone_groups(report, &baseline, root);
        assert_eq!(filtered.clone_groups.len(), 1);
        assert_eq!(filtered.clone_groups[0].instances.len(), 2);
        assert!(
            filtered.clone_groups[0]
                .instances
                .iter()
                .any(|i| i.file == std::path::Path::new("/project/src/c.ts"))
        );
    }

    #[test]
    fn recompute_stats_empty_report() {
        let report = DuplicationReport::default();
        let stats = recompute_stats(&report);
        assert_eq!(stats.clone_groups, 0);
        assert_eq!(stats.clone_instances, 0);
        assert_eq!(stats.duplicated_lines, 0);
        assert!((stats.duplication_percentage - 0.0).abs() < f64::EPSILON);
    }

    #[test]
    fn recompute_stats_deduplicates_overlapping_lines_in_same_file() {
        let group1 = make_group(
            vec![
                instance("/project/src/a.ts", 1, 5),
                instance("/project/src/b.ts", 1, 5),
            ],
            30,
            5,
        );
        let group2 = make_group(
            vec![
                instance("/project/src/a.ts", 3, 7),
                instance("/project/src/c.ts", 10, 14),
            ],
            30,
            5,
        );
        let mut report = make_report(vec![group1, group2], 10, 100);
        report.stats.total_lines = 100;
        let stats = recompute_stats(&report);
        assert_eq!(stats.duplicated_lines, 17);
        assert_eq!(stats.files_with_clones, 3);
    }

    #[test]
    fn recompute_stats_zero_total_lines_no_division_by_zero() {
        let mut report = DuplicationReport::default();
        report.stats.total_lines = 0;
        let stats = recompute_stats(&report);
        assert!((stats.duplication_percentage - 0.0).abs() < f64::EPSILON);
    }

    #[test]
    fn recompute_stats_computes_all_fields_from_groups() {
        let group1 = make_group(
            vec![
                instance("/project/src/a.ts", 1, 10),
                instance("/project/src/b.ts", 1, 10),
            ],
            50,
            10,
        );
        let group2 = make_group(
            vec![
                instance("/project/src/c.ts", 20, 25),
                instance("/project/src/d.ts", 20, 25),
            ],
            30,
            6,
        );
        let mut report = make_report(vec![group1, group2], 20, 500);
        report.stats.total_lines = 500;
        report.stats.total_tokens = 10000;
        let stats = recompute_stats(&report);
        assert_eq!(stats.clone_groups, 2);
        assert_eq!(stats.clone_instances, 4);
        assert_eq!(stats.duplicated_lines, 32);
        assert_eq!(stats.duplicated_tokens, 80);
        assert_eq!(stats.files_with_clones, 4);
        assert!((stats.duplication_percentage - 6.4).abs() < f64::EPSILON);
    }

    #[test]
    fn filter_by_changed_files_retains_groups_with_at_least_one_changed_instance() {
        let group = make_group(
            vec![instance("src/a.ts", 1, 10), instance("src/b.ts", 1, 10)],
            50,
            10,
        );
        let mut report = make_report(vec![group], 10, 1000);
        let changed: rustc_hash::FxHashSet<PathBuf> =
            std::iter::once(PathBuf::from("src/a.ts")).collect();

        filter_by_changed_files(&mut report, &changed, Path::new(""));

        assert_eq!(report.clone_groups.len(), 1);
        assert_eq!(
            report.clone_families.len(),
            1,
            "families should be rebuilt after filtering"
        );
    }

    #[test]
    fn filter_by_changed_files_removes_groups_with_no_changed_instances() {
        let group = make_group(
            vec![instance("src/a.ts", 1, 10), instance("src/b.ts", 1, 10)],
            50,
            10,
        );
        let mut report = make_report(vec![group], 10, 1000);
        let changed: rustc_hash::FxHashSet<PathBuf> =
            std::iter::once(PathBuf::from("src/c.ts")).collect();

        filter_by_changed_files(&mut report, &changed, Path::new(""));

        assert!(report.clone_groups.is_empty());
    }

    #[test]
    fn filter_by_changed_files_partial_group_retention() {
        let group1 = make_group(
            vec![instance("src/a.ts", 1, 10), instance("src/b.ts", 1, 10)],
            50,
            10,
        );
        let group2 = make_group(
            vec![instance("src/c.ts", 1, 10), instance("src/d.ts", 1, 10)],
            50,
            10,
        );
        let mut report = make_report(vec![group1, group2], 10, 1000);
        let changed: rustc_hash::FxHashSet<PathBuf> =
            std::iter::once(PathBuf::from("src/a.ts")).collect();

        filter_by_changed_files(&mut report, &changed, Path::new(""));

        assert_eq!(report.clone_groups.len(), 1);
        assert!(
            report.clone_groups[0]
                .instances
                .iter()
                .any(|i| i.file == std::path::Path::new("src/a.ts"))
        );
    }

    #[test]
    fn filter_by_diff_keeps_group_when_one_of_four_instances_overlaps() {
        let group = make_group(
            vec![
                instance("src/a.ts", 1, 10),
                instance("src/b.ts", 100, 110),
                instance("src/c.ts", 200, 210),
                instance("src/d.ts", 300, 310),
            ],
            50,
            10,
        );
        let mut report = make_report(vec![group], 10, 1000);
        let diff = DiffIndex::from_unified_diff(
            "diff --git a/src/a.ts b/src/a.ts\n\
             --- a/src/a.ts\n\
             +++ b/src/a.ts\n\
             @@ -4,1 +4,2 @@\n\
              ctx\n\
             +touched\n",
        );

        filter_by_diff(&mut report, &diff, Path::new(""));

        assert_eq!(
            report.clone_groups.len(),
            1,
            "group must survive when any one instance overlaps the diff"
        );
        assert_eq!(report.clone_groups[0].instances.len(), 4);
    }

    #[test]
    fn filter_by_diff_drops_group_with_no_instance_in_diff() {
        let group = make_group(
            vec![
                instance("src/a.ts", 100, 110),
                instance("src/b.ts", 100, 110),
            ],
            50,
            10,
        );
        let mut report = make_report(vec![group], 10, 1000);
        let diff = DiffIndex::from_unified_diff(
            "diff --git a/src/elsewhere.ts b/src/elsewhere.ts\n\
             --- a/src/elsewhere.ts\n\
             +++ b/src/elsewhere.ts\n\
             @@ -0,0 +1,1 @@\n\
             +noop\n",
        );

        filter_by_diff(&mut report, &diff, Path::new(""));

        assert!(report.clone_groups.is_empty());
    }

    #[test]
    fn filter_by_diff_drops_group_when_instance_path_matches_but_range_does_not() {
        let group = make_group(
            vec![
                instance("src/a.ts", 100, 110),
                instance("src/b.ts", 200, 210),
            ],
            50,
            10,
        );
        let mut report = make_report(vec![group], 10, 1000);
        let diff = DiffIndex::from_unified_diff(
            "diff --git a/src/a.ts b/src/a.ts\n\
             --- a/src/a.ts\n\
             +++ b/src/a.ts\n\
             @@ -4,1 +4,2 @@\n\
              ctx\n\
             +touched\n",
        );

        filter_by_diff(&mut report, &diff, Path::new(""));

        assert!(report.clone_groups.is_empty());
    }

    #[test]
    fn filter_by_diff_handles_long_instance_with_diff_in_middle() {
        let group = make_group(
            vec![
                instance("src/big.ts", 50, 250),
                instance("src/other.ts", 50, 250),
            ],
            500,
            200,
        );
        let mut report = make_report(vec![group], 10, 5000);
        let diff = DiffIndex::from_unified_diff(
            "diff --git a/src/big.ts b/src/big.ts\n\
             --- a/src/big.ts\n\
             +++ b/src/big.ts\n\
             @@ -149,1 +149,2 @@\n\
              ctx\n\
             +touched\n",
        );

        filter_by_diff(&mut report, &diff, Path::new(""));

        assert_eq!(report.clone_groups.len(), 1);
    }

    #[test]
    fn filter_by_workspaces_retains_group_with_instance_under_any_root() {
        let group = make_group(
            vec![
                instance("/p/packages/ui/src/a.ts", 1, 10),
                instance("/p/packages/api/src/b.ts", 1, 10),
            ],
            50,
            10,
        );
        let mut report = make_report(vec![group], 10, 1000);
        let roots = vec![PathBuf::from("/p/packages/ui")];

        filter_by_workspaces(&mut report, &roots.into(), Path::new("/p"));

        assert_eq!(report.clone_groups.len(), 1);
        assert_eq!(
            report.clone_families.len(),
            1,
            "families rebuilt after scoping"
        );
    }

    #[test]
    fn filter_by_workspaces_drops_group_with_no_instance_under_any_root() {
        let group = make_group(
            vec![
                instance("/p/packages/legacy/src/a.ts", 1, 10),
                instance("/p/packages/legacy/src/b.ts", 1, 10),
            ],
            50,
            10,
        );
        let mut report = make_report(vec![group], 10, 1000);
        let roots = vec![PathBuf::from("/p/packages/ui")];

        filter_by_workspaces(&mut report, &roots.into(), Path::new("/p"));

        assert!(report.clone_groups.is_empty());
    }

    #[test]
    fn filter_by_workspaces_union_of_multiple_roots() {
        let g_ui = make_group(
            vec![
                instance("/p/packages/ui/src/a.ts", 1, 10),
                instance("/p/packages/ui/src/b.ts", 1, 10),
            ],
            50,
            10,
        );
        let g_api = make_group(
            vec![
                instance("/p/packages/api/src/x.ts", 1, 10),
                instance("/p/packages/api/src/y.ts", 1, 10),
            ],
            50,
            10,
        );
        let g_legacy = make_group(
            vec![
                instance("/p/packages/legacy/src/c.ts", 1, 10),
                instance("/p/packages/legacy/src/d.ts", 1, 10),
            ],
            50,
            10,
        );
        let mut report = make_report(vec![g_ui, g_api, g_legacy], 30, 3000);
        let roots = vec![
            PathBuf::from("/p/packages/ui"),
            PathBuf::from("/p/packages/api"),
        ];

        filter_by_workspaces(&mut report, &roots.into(), Path::new("/p"));

        assert_eq!(
            report.clone_groups.len(),
            2,
            "ui + api retained, legacy dropped"
        );
    }

    #[test]
    fn location_keys_require_migration() {
        assert!(serde_json::from_str::<DuplicationBaselineData>(r#"{"clone_groups":[]}"#).is_err());
    }

    #[test]
    fn baseline_entry_count_prefers_fingerprints() {
        let root = Path::new("/project");
        let report = make_report(
            vec![make_group(
                vec![
                    instance("/project/src/a.ts", 1, 10),
                    instance("/project/src/b.ts", 1, 10),
                ],
                50,
                10,
            )],
            10,
            1000,
        );
        let baseline = DuplicationBaselineData::from_report(&report, root);

        assert_eq!(baseline.entry_count(), 1);
    }

    #[test]
    fn families_rebuilt_after_baseline_filter() {
        let root = Path::new("/project");
        let group1 = make_group(
            vec![
                instance("/project/src/a.ts", 1, 10),
                instance("/project/src/b.ts", 1, 10),
            ],
            50,
            10,
        );
        let group2 = make_group(
            vec![
                instance("/project/src/c.ts", 20, 30),
                instance("/project/src/d.ts", 20, 30),
            ],
            60,
            11,
        );

        let baseline_report = make_report(vec![group1.clone()], 10, 1000);
        let baseline = DuplicationBaselineData::from_report(&baseline_report, root);

        let report = make_report(vec![group1, group2], 10, 1000);
        let filtered = filter_new_clone_groups(report, &baseline, root);

        assert_eq!(filtered.clone_groups.len(), 1);
        assert_eq!(filtered.clone_families.len(), 1);
        assert_eq!(filtered.clone_families[0].groups.len(), 1);
    }

    #[test]
    fn recompute_stats_counts_redundant_token_copies() {
        let group = make_group(
            vec![
                instance("/project/src/a.ts", 1, 5),
                instance("/project/src/b.ts", 1, 5),
                instance("/project/src/c.ts", 1, 5),
            ],
            40,
            5,
        );
        let mut report = make_report(vec![group], 10, 100);
        report.stats.total_lines = 100;
        report.stats.total_tokens = 500;
        let stats = recompute_stats(&report);
        assert_eq!(stats.duplicated_tokens, 80);
    }
}
