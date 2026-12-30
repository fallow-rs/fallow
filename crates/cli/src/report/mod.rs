use crate::report::human::HumanFlags;
mod badge;
pub mod baseline_advisory_text;
pub mod ci;
pub(crate) mod codeclimate;
mod compact;
pub(crate) mod config_pattern_text;
pub mod duplication_grouping;
mod duplication_json;
pub(crate) mod gate_outcome_text;
pub mod github;
pub mod github_annotations;
pub mod github_summary;
pub mod grouping;
pub(crate) mod grouping_note;
mod human;
mod json;
mod markdown;
pub(crate) mod mutation_evidence;
pub(crate) mod notices;
pub(crate) mod request_outcome_text;
pub(crate) mod sarif;
pub(crate) mod sarif_mutation;
mod shared;
mod status;
pub(crate) mod suggestions;
#[cfg(test)]
mod test_helpers;

use fallow_engine::duplication::EngineCloneMetadata;
use std::path::Path;
use std::process::ExitCode;
use std::time::Duration;

use fallow_config::{OutputFormat, RulesConfig, Severity};
use fallow_output::SymbolReport;
use fallow_output::duplication_output::DuplicationGrouping;
#[cfg(test)]
use fallow_output::normalize_uri;
use fallow_types::duplication::DuplicationReport;
use fallow_types::results::AnalysisResults;
use fallow_types::trace::{
    CloneTrace, DependencyTrace, ExportTrace, FileTrace, ImpactClosureTrace, PipelineTimings,
};

use crate::{exit_codes::exit_invalid_input, report::sink::outln};

pub(crate) use fallow_output::host::{colorize, format_bytes, sink};
pub use fallow_output::strip_root_prefix;
pub use grouping::OwnershipResolver;
pub(crate) use human::duplication::MAX_CLONE_GROUPS;
pub(crate) use human::health::{render_health_score, render_health_trend};
pub(crate) use human::traces::{format_trace_caveat, print_trace_caveat};
pub(crate) use human::{build_section_header, format_path};
pub(crate) use markdown::{print_saved_markdown, saved_markdown_unsupported};
pub(crate) use status::{
    HumanStatus, format_type_aware_blocking_diagnostics, line as human_status_line,
    semantic_status, type_aware_meta_status,
};

/// The three line-groups of a human `fallow audit --walkthrough` render: the
/// orientation header and final status (stderr), and the staged tour body
/// (stdout). The entry point in `audit_brief.rs` owns the stream split; this
/// keeps the pure line builder behind the private `human` module while exposing
/// exactly what the entry point needs.
pub(crate) struct WalkthroughHumanRender {
    /// Review Focus orientation header lines (stderr).
    pub(crate) header: Vec<String>,
    /// The staged tour body lines (stdout).
    pub(crate) body: Vec<String>,
    /// The final green status line (stderr).
    pub(crate) status: String,
}

/// The root-relative files (in `direction.order`) the local ledger marked viewed
/// against the guide's current hash. Exposed so the markdown surface can collapse
/// the same viewed files into Cleared that the human surface does, keeping the two
/// formats consistent on the same on-disk `--mark-viewed` state.
#[must_use]
pub(crate) fn walkthrough_viewed_files(
    guide: &fallow_output::StandardWalkthroughGuide,
    viewed: &crate::walkthrough_state::ViewedState,
) -> Vec<String> {
    human::walkthrough::viewed_files_for(guide, viewed)
}

/// Build the human walkthrough tour from the in-memory guide. Pure: no IO, no
/// mutation. `viewed` decorates each file row; `show_cleared` expands the
/// Cleared panel.
#[must_use]
pub(crate) fn build_walkthrough_human(
    guide: &fallow_output::StandardWalkthroughGuide,
    viewed: &crate::walkthrough_state::ViewedState,
    show_cleared: bool,
) -> WalkthroughHumanRender {
    let input = human::walkthrough::WalkthroughHumanInput {
        guide,
        viewed,
        show_cleared,
    };
    WalkthroughHumanRender {
        header: human::walkthrough::build_focus_header(guide, viewed),
        body: human::walkthrough::build_walkthrough_human_lines(&input),
        status: human::walkthrough::build_status_line(guide, viewed),
    }
}

fallow_types::flag_set! {
    /// Flags for [`ReportContext`].
    pub(crate) struct ReportContextFlags {
        QUIET,
        EXPLAIN,
        /// When set, print a concise summary instead of the full report.
        SUMMARY,
        /// Human-only: print the summary renderer's own title line. Combined mode
        /// already prints section headers, so it disables this to avoid duplicate
        /// "Dead Code" / "Dead Code Summary" headings.
        SUMMARY_HEADING,
        /// Human-only: print a one-line hint pointing at `fallow explain`.
        SHOW_EXPLAIN_TIP,
        /// Whether config-edit actions can be applied by `fallow fix`.
        ///
        /// This is caller-provided because an explicit `--config` path is fixable
        /// even when default config discovery from the root would find nothing.
        CONFIG_FIXABLE,
        /// Dead-code JSON only: whether the analysis ran in production mode.
        PRODUCTION,
        /// When set, the human health renderer skips the `● Health score:` and
        /// trend table sections because they have already been rendered upstream
        /// (combined-mode orientation header). Standalone `fallow health` keeps
        /// the default `false` and renders both sections inline.
        SKIP_SCORE_AND_TREND,
        /// Human-only: whether `--css` was requested. When `true` but no stylesheet
        /// was import-reachable, the CSS-health section renders an explanatory note
        /// instead of being silently omitted. Defaults `false` for non-css callers.
        CSS_REQUESTED,
        /// Duplication JSON only: whether each clone instance carries its verbatim
        /// source text. `false` is `fallow duplication --no-fragments`. Every other
        /// renderer and analysis ignores it.
        INCLUDE_FRAGMENTS,
    }
}

/// Shared context for all report dispatch functions.
///
/// Bundles the common parameters that every format renderer needs,
/// replacing per-parameter threading through the dispatch match arms.
pub(crate) struct ReportContext<'a> {
    pub(crate) package_baselines: &'a [fallow_output::PackageBaselineStatus],
    pub(crate) root: &'a Path,
    pub(crate) rules: &'a RulesConfig,
    /// Workspace diagnostics captured by the analysis that owns this report.
    pub(crate) workspace_diagnostics: &'a [fallow_config::WorkspaceDiagnostic],
    pub(crate) elapsed: Duration,
    pub(crate) flags: ReportContextFlags,
    /// Provenance for the opt-in TypeScript semantic analysis pass.
    pub(crate) type_aware: Option<&'a fallow_types::envelope::TypeAwareMeta>,
    /// Optional label for semantic metadata when one command renders multiple
    /// analysis scopes into the same stream.
    pub(crate) type_aware_scope: Option<&'static str>,
    /// When set, group all output by this resolver.
    pub(crate) group_by: Option<OwnershipResolver>,
    /// Limit displayed items per section (--top N).
    pub(crate) top: Option<usize>,
    /// When a baseline was loaded: (total entries in baseline, entries that matched).
    pub(crate) baseline_matched: Option<(usize, usize)>,
    /// This run's full view of the loaded baseline, for the JSON envelope's
    /// `baseline_staleness`. Carries what `baseline_matched` cannot: whether the
    /// run was change-scoped, the advisory verdict and the
    /// `--fail-on-stale-baseline` verdict.
    pub(crate) baseline_staleness: Option<fallow_output::BaselineStaleness>,
    /// The answer to `--finding-id`, for the JSON envelope's
    /// `finding_id_query`. `None` keeps the key off the wire.
    pub(crate) finding_id_query: Option<fallow_output::FindingIdQuery>,
    /// Every gate this run evaluated, for the JSON envelope's `gate_outcomes`.
    /// `None` when the run evaluated none, which keeps the key off the wire.
    pub(crate) gate_outcomes: Option<fallow_output::GateOutcomes>,
    /// The number of files an armed `parse-error` gate failed on, 0 when the
    /// gate is off or passed. The human status lines of dead code and
    /// duplication read it, so a run with no finding does not say it is clean
    /// while the gate fails it.
    pub(crate) failed_parse_files: usize,
    /// Presentation style for report JSON. Non-JSON renderers ignore it.
    pub(crate) json_style: crate::json_style::JsonStyle,
    /// Human dead-code only: where the architecture findings render. Every
    /// other renderer and format ignores it.
    pub(crate) architecture_layout: ArchitectureLayout,
}

/// Where the human dead-code report renders the architecture findings
/// (import cycles, boundary violations and rule-pack policy violations).
///
/// The layout changes the human lines. The findings, the totals and the
/// footer stay the same. In JSON, `Only` changes the command that
/// `next_steps` names and the `_meta.docs` URL; see [`ArchitectureLayout::command`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum ArchitectureLayout {
    /// Inside the dead-code "Structure" and "Policy" categories (`fallow dead-code`).
    #[default]
    Embedded,
    /// In one "Architecture" category after the dead-code categories (bare `fallow`).
    Split,
    /// Under one "Architecture" category (`fallow architecture`).
    Only,
}

/// The subcommand name of `fallow architecture`.
const ARCHITECTURE_COMMAND: &str = "architecture";

impl ArchitectureLayout {
    /// The subcommand that a JSON report in this layout names in its
    /// `next_steps` and `_meta.docs`: `architecture` for `Only`, else `dead-code`.
    pub(crate) const fn command(self) -> &'static str {
        match self {
            Self::Only => ARCHITECTURE_COMMAND,
            Self::Embedded | Self::Split => "dead-code",
        }
    }

    /// The JSON envelope that a report in this layout writes:
    /// `architecture` for `Only`, else `dead-code`.
    ///
    /// Bare `fallow --only-analyses architecture` also uses `Only`, but its JSON and
    /// CI formats go through the combined renderer and never reach the
    /// dead-code JSON path, so the combined shape does not change.
    pub(crate) const fn envelope(self) -> fallow_output::CheckEnvelope {
        match self {
            Self::Only => fallow_output::CheckEnvelope::Architecture,
            Self::Embedded | Self::Split => fallow_output::CheckEnvelope::DeadCode,
        }
    }
}

/// Number of findings in the architecture section of the shared analysis.
pub(crate) fn architecture_finding_count(
    results: &fallow_types::results::AnalysisResults,
) -> usize {
    results.circular_dependencies.len()
        + results.re_export_cycles.len()
        + results.package_cycles.len()
        + results.boundary_violations.len()
        + results.boundary_coverage_violations.len()
        + results.boundary_call_violations.len()
        + results.policy_violations.len()
}

/// Strip the project root prefix from a path for display, falling back to the full path.
#[must_use]
pub(crate) fn relative_path<'a>(path: &'a Path, root: &Path) -> &'a Path {
    path.strip_prefix(root).unwrap_or(path)
}

/// Format a path for human-facing display: project-relative when the path is
/// under `root`, falling back to the full path otherwise. Always
/// forward-slash-normalized so Windows backslashes do not leak into
/// terminal output.
///
/// Use this for any human-output site that today renders bare `file_name()`,
/// since bare basenames are ambiguous in Nx / Angular / Rust-workspace layouts
/// where many files share names like `index.ts`, `mod.rs`, or
/// `*.component.ts`. See issue #547.
#[must_use]
pub(crate) fn format_display_path(path: &Path, root: &Path) -> String {
    relative_path(path, root)
        .display()
        .to_string()
        .replace('\\', "/")
}

/// Split a path string into (directory, filename) for display.
/// Directory includes the trailing `/`. If no directory, returns `("", filename)`.
#[must_use]
fn split_dir_filename(path: &str) -> (&str, &str) {
    path.rfind('/')
        .map_or(("", path), |pos| (&path[..=pos], &path[pos + 1..]))
}

/// Return `"s"` for plural or `""` for singular.
#[must_use]
pub(crate) const fn plural(n: usize) -> &'static str {
    if n == 1 { "" } else { "s" }
}

/// Serialize a spec-defined JSON value with its established pretty formatting.
///
/// On success prints the JSON and returns `ExitCode::SUCCESS`.
/// On serialization failure prints an error to stderr and returns exit code 2.
pub(crate) fn emit_json<T: serde::Serialize + ?Sized>(value: &T, kind: &str) -> ExitCode {
    match write_pretty_report(value) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            errln!("Error: failed to serialize {kind} output: {e}");
            exit_invalid_input()
        }
    }
}

/// Write an indented JSON document and a newline to the report output.
///
/// The document goes to the output in chunks, so a large report needs no
/// second copy of its text in memory.
pub(crate) fn write_pretty_report<T: serde::Serialize + ?Sized>(
    value: &T,
) -> Result<(), serde_json::Error> {
    sink::write_streamed_line(|writer| fallow_output::write_pretty_json(writer, value))
}

/// Serialize report JSON with the requested presentation style.
pub(crate) use fallow_output::host::{emit_kind_json, emit_report_json};

pub(crate) struct CheckJsonRenderInput<'a> {
    pub(crate) package_baselines: &'a [fallow_output::PackageBaselineStatus],
    pub(crate) results: &'a AnalysisResults,
    pub(crate) root: &'a Path,
    pub(crate) elapsed: Duration,
    pub(crate) type_aware: Option<&'a fallow_types::envelope::TypeAwareMeta>,
    pub(crate) regression: Option<&'a crate::regression::RegressionOutcome>,
    pub(crate) baseline_matched: Option<(usize, usize)>,
    pub(crate) baseline_staleness: Option<fallow_output::BaselineStaleness>,
    pub(crate) gate_outcomes: Option<fallow_output::GateOutcomes>,
    pub(crate) config_fixable: bool,
    pub(crate) production: bool,
    pub(crate) workspace_diagnostics: &'a [fallow_config::WorkspaceDiagnostic],
    pub(crate) json_style: crate::json_style::JsonStyle,
}

pub(crate) fn render_check_json(
    input: &CheckJsonRenderInput<'_>,
) -> Result<String, serde_json::Error> {
    json::render_json(&json::PrintJsonInput {
        package_baselines: input.package_baselines,
        results: input.results,
        root: input.root,
        elapsed: input.elapsed,
        explain: false,
        type_aware: input.type_aware,
        regression: input.regression,
        baseline_matched: input.baseline_matched,
        baseline_staleness: input.baseline_staleness,
        finding_id_query: None,
        gate_outcomes: input.gate_outcomes.clone(),
        config_fixable: input.config_fixable,
        production: input.production,
        workspace_diagnostics: input.workspace_diagnostics,
        json_style: input.json_style,
        envelope: fallow_output::CheckEnvelope::DeadCode,
    })
}

/// Elide the common directory prefix between a base path and a target path.
/// Only strips complete directory segments (never partial filenames).
/// Returns the remaining suffix of `target`.
///
/// Example: `elide_common_prefix("a/b/c/foo.ts", "a/b/d/bar.ts")` → `"d/bar.ts"`
#[must_use]
fn elide_common_prefix<'a>(base: &str, target: &'a str) -> &'a str {
    let mut last_sep = 0;
    for (i, (a, b)) in base.bytes().zip(target.bytes()).enumerate() {
        if a != b {
            break;
        }
        if a == b'/' {
            last_sep = i + 1;
        }
    }
    if last_sep > 0 && last_sep <= target.len() {
        &target[last_sep..]
    } else {
        target
    }
}

/// Compute a SARIF-compatible relative URI from an absolute path and project root.
#[cfg(test)]
fn relative_uri(path: &Path, root: &Path) -> String {
    normalize_uri(&relative_path(path, root).display().to_string())
}

/// Severity level for human-readable output.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Level {
    Warn,
    Info,
    Error,
}

#[must_use]
const fn severity_to_level(s: Severity) -> Level {
    match s {
        Severity::Error => Level::Error,
        Severity::Warn => Level::Warn,
        Severity::Off => Level::Info,
    }
}

/// Whether a gate of the run fails it, for the mark of the human status line.
///
/// A context without gate outcomes (watch mode) keeps the failure mark for a
/// run with findings.
fn run_fails(ctx: &ReportContext<'_>) -> bool {
    ctx.gate_outcomes
        .as_ref()
        .is_none_or(fallow_output::GateOutcomes::fails_run)
}

/// Show a failure on the human status line when an enforced gate fails.
fn duplication_run_fails(ctx: &ReportContext<'_>) -> bool {
    ctx.gate_outcomes
        .as_ref()
        .is_some_and(fallow_output::GateOutcomes::fails_run)
}

fn print_shared_state(
    results: &AnalysisResults,
    ctx: &ReportContext<'_>,
    output: OutputFormat,
) -> Result<(), ExitCode> {
    if let Some(inventory) = &results.shared_state {
        if ctx.group_by.is_some()
            || !matches!(
                output,
                OutputFormat::Human | OutputFormat::Json | OutputFormat::Markdown
            )
        {
            return Err(crate::emit_input_error(
                "shared-state inventory supports ungrouped human, json and markdown output",
                output,
            ));
        }
        if matches!(output, OutputFormat::Human) {
            outln!(
                "{}",
                fallow_output::shared_state::markdown(inventory, ctx.root)
            );
        }
    }
    Ok(())
}

/// Write the `--json-file` report with `render`, which gets `ctx` with the
/// JSON style of the file. `ctx` keeps its stdout style afterwards.
pub(crate) fn write_json_file(
    ctx: &mut ReportContext<'_>,
    render: impl FnOnce(&ReportContext<'_>) -> ExitCode,
) {
    crate::json_file::write(|style| {
        let stdout_style = std::mem::replace(&mut ctx.json_style, style);
        let code = render(ctx);
        ctx.json_style = stdout_style;
        code
    });
}

/// [`write_json_file`] for the duplication report.
pub(crate) fn write_duplication_json_file(report: &DuplicationReport, ctx: &mut ReportContext<'_>) {
    write_json_file(ctx, |ctx| {
        print_duplication_report(report, ctx, OutputFormat::Json)
    });
}

fn print_check_summary(results: &AnalysisResults, ctx: &ReportContext<'_>) {
    human::check::print_check_summary(
        results,
        ctx.rules,
        ctx.elapsed,
        ctx.flags.contains(ReportContextFlags::QUIET),
        human::check::SummaryStyle {
            heading: ctx
                .flags
                .contains(ReportContextFlags::SUMMARY_HEADING)
                .then_some(if ctx.architecture_layout == ArchitectureLayout::Only {
                    "Architecture Summary"
                } else {
                    "Dead Code Summary"
                }),
            layout: ctx.architecture_layout,
        },
        human::check::RunStatus {
            run_fails: run_fails(ctx),
            failed_parse_files: ctx.failed_parse_files,
        },
    );
    if let Some(resolver) = &ctx.group_by {
        for group in grouping::group_analysis_results(results, ctx.root, resolver) {
            let total = group.results.total_findings();
            sink::outln!(
                "  {}: {total} finding{}",
                fallow_output::display_text(&group.key),
                plural(total)
            );
        }
    }
}

/// Print analysis results in the configured format.
/// Returns exit code 2 if serialization fails, SUCCESS otherwise.
///
/// When `regression` is `Some`, the JSON format includes a `regression` key in the output envelope.
/// When `ctx.group_by` is `Some`, results are partitioned into labeled groups before rendering.
pub(crate) fn print_results(
    results: &AnalysisResults,
    ctx: &ReportContext<'_>,
    output: OutputFormat,
    regression: Option<&crate::regression::RegressionOutcome>,
) -> ExitCode {
    if let Err(code) = print_shared_state(results, ctx, output) {
        return code;
    }
    if let Some(ref resolver) = ctx.group_by
        && !(matches!(output, OutputFormat::Human)
            && ctx.flags.contains(ReportContextFlags::SUMMARY))
    {
        let groups = grouping::group_analysis_results(results, ctx.root, resolver);
        return print_grouped_results(&groups, results, ctx, output, resolver);
    }

    match output {
        OutputFormat::Human => {
            if ctx.flags.contains(ReportContextFlags::SUMMARY) {
                print_check_summary(results, ctx);
            } else {
                human::print_human(&human::PrintHumanInput {
                    results,
                    root: ctx.root,
                    rules: ctx.rules,
                    elapsed: ctx.elapsed,
                    flags: fallow_types::flag_set!(HumanFlags {
                        QUIET: ctx.flags.contains(ReportContextFlags::QUIET),
                        SHOW_EXPLAIN_TIP: ctx.flags.contains(ReportContextFlags::SHOW_EXPLAIN_TIP),
                        EXPLAIN: ctx.flags.contains(ReportContextFlags::EXPLAIN),
                        RUN_FAILS: run_fails(ctx),
                    }),
                    top: ctx.top,
                    failed_parse_files: ctx.failed_parse_files,
                    architecture_layout: ctx.architecture_layout,
                });
            }
            crate::report::sink::mark_rendered();
            ExitCode::SUCCESS
        }
        OutputFormat::Json => json::print_json(&json::PrintJsonInput {
            package_baselines: ctx.package_baselines,
            results,
            root: ctx.root,
            elapsed: ctx.elapsed,
            explain: ctx.flags.contains(ReportContextFlags::EXPLAIN),
            type_aware: ctx.type_aware,
            regression,
            baseline_matched: ctx.baseline_matched,
            baseline_staleness: ctx.baseline_staleness,
            finding_id_query: ctx.finding_id_query.clone(),
            gate_outcomes: ctx.gate_outcomes.clone(),
            config_fixable: ctx.flags.contains(ReportContextFlags::CONFIG_FIXABLE),
            production: ctx.flags.contains(ReportContextFlags::PRODUCTION),
            workspace_diagnostics: ctx.workspace_diagnostics,
            json_style: ctx.json_style,
            envelope: ctx.architecture_layout.envelope(),
        }),
        OutputFormat::Compact => {
            compact::print_compact(results, ctx.root);
            compact::print_type_aware_compact(ctx.type_aware, ctx.type_aware_scope);
            ExitCode::SUCCESS
        }
        OutputFormat::Sarif => sarif::print_sarif(
            results,
            ctx.root,
            ctx.rules,
            ctx.type_aware,
            ctx.workspace_diagnostics,
        ),
        OutputFormat::Markdown => {
            markdown::print_markdown(results, ctx.root);
            markdown::print_type_aware_markdown(ctx.type_aware, ctx.type_aware_scope);
            markdown::print_config_pattern_markdown(ctx.workspace_diagnostics);
            crate::report::sink::mark_rendered();
            ExitCode::SUCCESS
        }
        OutputFormat::CodeClimate => codeclimate::print_codeclimate(results, ctx.root, ctx.rules),
        OutputFormat::GithubAnnotations => print_check_github_annotations(results, ctx),
        OutputFormat::GithubSummary => {
            print_check_github_format(results, ctx, GithubTarget::Summary)
        }
        ci_format => print_results_ci_comment(results, ctx, ci_format),
    }
}

/// Which GitHub-native renderer a dispatch arm targets.
#[derive(Clone, Copy)]
enum GithubTarget {
    Annotations,
    Summary,
}

fn print_github_format(
    kind: github_annotations::EnvelopeKind,
    envelope: &serde_json::Value,
    root: &Path,
    target: GithubTarget,
) -> ExitCode {
    match target {
        GithubTarget::Annotations => github_annotations::print_annotations(kind, envelope, root),
        GithubTarget::Summary => github_summary::print_summary(kind, envelope, root),
    }
}

/// Render dead-code results as GitHub workflow-command annotations by
/// building the same JSON envelope `--format json` serializes and feeding it
/// to the value-driven renderer (which keeps `fallow report --from` output
/// byte-identical to the direct format run).
fn print_check_github_annotations(results: &AnalysisResults, ctx: &ReportContext<'_>) -> ExitCode {
    print_check_github_format(results, ctx, GithubTarget::Annotations)
}

fn print_check_github_format(
    results: &AnalysisResults,
    ctx: &ReportContext<'_>,
    target: GithubTarget,
) -> ExitCode {
    match json::api_check_json_document_with_config_fixable_meta_and_extras(
        results,
        ctx.root,
        ctx.elapsed,
        ctx.flags.contains(ReportContextFlags::CONFIG_FIXABLE),
        None,
        // This envelope is a render input for the GitHub-native targets, so it
        // carries exactly what those two surfaces state: the scope the run
        // covered (issues #2687, #2688), the gate inventory, and this run's view
        // of the loaded baseline. Leaving the last two defaulted made the
        // `Gate outcomes:` line and the baseline advisory reachable only through
        // `fallow report --from`, so a direct run and a re-render of its own
        // envelope disagreed (issue #2734).
        fallow_output::json_output::CheckJsonExtraOutputs {
            request_outcomes: crate::requests::request_outcomes(),
            baseline_staleness: ctx.baseline_staleness,
            gate_outcomes: ctx.gate_outcomes.clone(),
            ..Default::default()
        },
        ctx.workspace_diagnostics,
        ctx.architecture_layout.envelope(),
    ) {
        Ok(envelope) => print_github_format(
            ctx.architecture_layout.envelope().into(),
            &envelope,
            ctx.root,
            target,
        ),
        Err(e) => {
            errln!("Error: failed to serialize results: {e}");
            exit_invalid_input()
        }
    }
}

/// The note a CI comment or review body carries: the type-aware message, the
/// baseline advisory, the gate verdict, whether the run did what it was asked,
/// a grouping this target cannot carry, or any combination of them.
///
/// Shared by the live renderers and by `fallow report --from`, because the two
/// must produce byte-identical bodies for one envelope and that parity has its
/// own suite. The clauses join in a fixed order, so two identical runs render
/// identical bodies and a run that has nothing to say renders no note at all.
///
/// `grouping_dropped` is the `--group-by` mode when one was requested, because
/// every target this note reaches renders one flat document (issue #2691).
pub fn ci_status_note(
    existing: Option<&'static str>,
    baseline_advisory: Option<&str>,
    gates: Option<&fallow_output::GateOutcomes>,
    requests: Option<&fallow_output::RequestOutcomes>,
    grouping_dropped: Option<&str>,
) -> Option<String> {
    let gate_summary = gate_outcome_text::summary_line_for_gates(gates);
    let request_summary = request_outcome_text::summary_line_for_requests(requests);
    let grouping_clause = grouping_dropped.map(grouping_note::dropped_grouping_clause);
    join_status_clauses(&[
        existing,
        baseline_advisory,
        gate_summary.as_deref(),
        request_summary.as_deref(),
        grouping_clause.as_deref(),
    ])
}

/// Space-join the clauses a status note is made of, dropping the absent ones.
///
/// Order is fixed: the type-aware message first because it says the analysis
/// was incomplete, then the baseline advisory as the specific fact, then the
/// gate inventory as the summary, then what the run was asked to do, and last
/// the grouping this target could not carry. Both comment renderers emit the
/// note as a single `> ` blockquote line, so the join is a space rather than a
/// newline.
pub(crate) fn join_status_clauses(clauses: &[Option<&str>]) -> Option<String> {
    let joined = clauses
        .iter()
        .filter_map(|clause| clause.filter(|value| !value.is_empty()))
        .collect::<Vec<_>>()
        .join(" ");
    (!joined.is_empty()).then_some(joined)
}

/// Render the CI comment / review / badge fallback arms for dead-code results.
fn print_results_ci_comment(
    results: &AnalysisResults,
    ctx: &ReportContext<'_>,
    output: OutputFormat,
) -> ExitCode {
    // Analysis-root-relative on purpose: the review renderer applies the
    // presentation prefix after its diff lookups, and rebasing here would
    // prefix twice and key the filter in the wrong namespace.
    let findings = fallow_output::build_dead_code_codeclimate(results, ctx.root, ctx.rules);
    let incomplete = ci::required_type_aware_incomplete(ctx.type_aware);
    let conclusion = incomplete.then_some(fallow_output::PrDecisionConclusion::Failure);
    let advisory =
        baseline_advisory_text::advisory_line_for_staleness(ctx.baseline_staleness.as_ref());
    let requests = crate::requests::request_outcomes();
    let grouping_dropped = dropped_grouping_mode(ctx, output);
    let status_message = ci_status_note(
        incomplete.then_some(ci::TYPE_AWARE_INCOMPLETE_MESSAGE),
        advisory.as_deref(),
        ctx.gate_outcomes.as_ref(),
        requests.as_ref(),
        grouping_dropped,
    );
    print_ci_comment_format_with_status(
        ctx.architecture_layout.command(),
        &findings,
        output,
        conclusion,
        ci::pr_comment::PrCommentStatus {
            message: status_message.as_deref(),
            gates: &gate_outcome_text::gate_rows_for_gates(ctx.gate_outcomes.as_ref()),
            config_patterns: ctx.workspace_diagnostics,
            audit_gate: None,
            evidence: ci::pr_comment::RunEvidence::Complete,
        },
        fallow_engine::programmatic::gates::exit_code(ctx.gate_outcomes.as_ref()),
    )
    .unwrap_or_else(|| {
        errln!("Error: badge format is only supported for the health command");
        exit_invalid_input()
    })
}

/// Render grouped results across all output formats.
fn print_grouped_results(
    groups: &[grouping::ResultGroup],
    original: &AnalysisResults,
    ctx: &ReportContext<'_>,
    output: OutputFormat,
    resolver: &OwnershipResolver,
) -> ExitCode {
    match output {
        OutputFormat::Human => {
            human::print_grouped_human(&human::PrintGroupedHumanInput {
                groups,
                root: ctx.root,
                rules: ctx.rules,
                elapsed: ctx.elapsed,
                quiet: ctx.flags.contains(ReportContextFlags::QUIET),
                resolver: Some(resolver),
                explain: ctx.flags.contains(ReportContextFlags::EXPLAIN),
                run_fails: run_fails(ctx),
                failed_parse_files: ctx.failed_parse_files,
                architecture_layout: ctx.architecture_layout,
            });
            ExitCode::SUCCESS
        }
        OutputFormat::Json => json::print_grouped_json(&json::PrintGroupedJsonInput {
            package_baselines: ctx.package_baselines,
            groups,
            original,
            root: ctx.root,
            elapsed: ctx.elapsed,
            explain: ctx.flags.contains(ReportContextFlags::EXPLAIN),
            type_aware: ctx.type_aware,
            resolver,
            config_fixable: ctx.flags.contains(ReportContextFlags::CONFIG_FIXABLE),
            production: ctx.flags.contains(ReportContextFlags::PRODUCTION),
            baseline_staleness: ctx.baseline_staleness,
            finding_id_query: ctx.finding_id_query.clone(),
            gate_outcomes: ctx.gate_outcomes.clone(),
            workspace_diagnostics: ctx.workspace_diagnostics,
            json_style: ctx.json_style,
            envelope: ctx.architecture_layout.envelope(),
        }),
        OutputFormat::Compact => {
            compact::print_grouped_compact(groups, ctx.root);
            compact::print_type_aware_compact(ctx.type_aware, ctx.type_aware_scope);
            ExitCode::SUCCESS
        }
        OutputFormat::Markdown => {
            markdown::print_grouped_markdown(groups, ctx.root, original.cascade_hidden);
            markdown::print_type_aware_markdown(ctx.type_aware, ctx.type_aware_scope);
            markdown::print_config_pattern_markdown(ctx.workspace_diagnostics);
            ExitCode::SUCCESS
        }
        OutputFormat::Sarif => sarif::print_grouped_sarif(
            original,
            ctx.root,
            ctx.rules,
            resolver,
            ctx.type_aware,
            ctx.workspace_diagnostics,
        ),
        OutputFormat::CodeClimate => {
            codeclimate::print_grouped_codeclimate(original, ctx.root, ctx.rules, resolver)
        }
        // The GitHub-native formats have no grouping concept, so they render
        // the ungrouped document from the original results and say so on
        // stderr. Deliberately stderr only: both documents COULD carry the
        // sentence (each already appends the gate and request lines), but a
        // dropped grouping is a fact about the invocation rather than about the
        // findings, and neither document has a reader who can act on it. The
        // comment and review bodies carry the clause because a human reads them
        // and would otherwise take the flat list for a grouped one (issue
        // #2691).
        OutputFormat::GithubAnnotations => {
            dropped_grouping_mode(ctx, output);
            print_check_github_annotations(original, ctx)
        }
        OutputFormat::GithubSummary => {
            dropped_grouping_mode(ctx, output);
            print_check_github_format(original, ctx, GithubTarget::Summary)
        }
        ci_format => print_results_ci_comment(original, ctx, ci_format),
    }
}

/// Print duplication analysis results in the configured format.
pub(crate) fn print_duplication_report(
    report: &DuplicationReport,
    ctx: &ReportContext<'_>,
    output: OutputFormat,
) -> ExitCode {
    if let Some(ref resolver) = ctx.group_by
        && !(matches!(output, OutputFormat::Human)
            && ctx.flags.contains(ReportContextFlags::SUMMARY))
    {
        let grouping = duplication_grouping::build_duplication_grouping(report, ctx.root, resolver);
        return print_grouped_duplication_report(report, &grouping, ctx, output, resolver);
    }

    match output {
        OutputFormat::Human => {
            if ctx.flags.contains(ReportContextFlags::SUMMARY) {
                human::duplication::print_duplication_summary(
                    report,
                    ctx.elapsed,
                    ctx.flags.contains(ReportContextFlags::QUIET),
                    ctx.flags.contains(ReportContextFlags::SUMMARY_HEADING),
                    duplication_run_fails(ctx),
                    ctx.failed_parse_files,
                );
                if let Some(resolver) = &ctx.group_by {
                    let grouping = duplication_grouping::build_duplication_grouping(
                        report, ctx.root, resolver,
                    );
                    for group in grouping.groups {
                        sink::outln!(
                            "  {}: {} clone group{}, {} duplicated line{}",
                            fallow_output::display_text(&group.key),
                            group.stats.clone_groups,
                            plural(group.stats.clone_groups),
                            group.stats.duplicated_lines,
                            plural(group.stats.duplicated_lines)
                        );
                    }
                }
            } else {
                human::print_duplication_human(
                    report,
                    ctx.root,
                    ctx.elapsed,
                    ctx.failed_parse_files,
                    fallow_types::flag_set!(HumanFlags {
                        QUIET: ctx.flags.contains(ReportContextFlags::QUIET),
                        SHOW_EXPLAIN_TIP: ctx.flags.contains(ReportContextFlags::SHOW_EXPLAIN_TIP),
                        EXPLAIN: ctx.flags.contains(ReportContextFlags::EXPLAIN),
                        RUN_FAILS: duplication_run_fails(ctx),
                    }),
                );
            }
            ExitCode::SUCCESS
        }
        OutputFormat::Json => json::print_duplication_json(
            report,
            ctx.root,
            ctx.elapsed,
            &json::DuplicationJsonRender {
                package_baselines: ctx.package_baselines,
                explain: ctx.flags.contains(ReportContextFlags::EXPLAIN),
                include_fragments: ctx.flags.contains(ReportContextFlags::INCLUDE_FRAGMENTS),
                baseline_staleness: ctx.baseline_staleness,
                gate_outcomes: ctx.gate_outcomes.clone(),
                request_outcomes: crate::requests::request_outcomes(),
            },
            ctx.workspace_diagnostics,
            ctx.json_style,
        ),
        OutputFormat::Compact => {
            compact::print_duplication_compact(report, ctx.root);
            ExitCode::SUCCESS
        }
        OutputFormat::Sarif => sarif::print_duplication_sarif(report, ctx.root),
        OutputFormat::Markdown => {
            markdown::print_duplication_markdown(report, ctx.root);
            ExitCode::SUCCESS
        }
        OutputFormat::CodeClimate => codeclimate::print_duplication_codeclimate(report, ctx.root),
        OutputFormat::GithubAnnotations => {
            print_duplication_github_format(report, ctx, GithubTarget::Annotations)
        }
        OutputFormat::GithubSummary => {
            print_duplication_github_format(report, ctx, GithubTarget::Summary)
        }
        ci_format => print_duplication_ci_comment(report, ctx.root, ci_format, ctx, None),
    }
}

/// Render duplication results in a GitHub-native format from the same JSON
/// envelope `--format json` serializes.
fn print_duplication_github_format(
    report: &DuplicationReport,
    ctx: &ReportContext<'_>,
    target: GithubTarget,
) -> ExitCode {
    match json::api_duplication_json_document(
        report,
        ctx.root,
        ctx.elapsed,
        &json::DuplicationJsonRender {
            package_baselines: ctx.package_baselines,
            explain: ctx.flags.contains(ReportContextFlags::EXPLAIN),
            include_fragments: ctx.flags.contains(ReportContextFlags::INCLUDE_FRAGMENTS),
            baseline_staleness: ctx.baseline_staleness,
            gate_outcomes: ctx.gate_outcomes.clone(),
            request_outcomes: crate::requests::request_outcomes(),
        },
        ctx.workspace_diagnostics,
    ) {
        Ok(envelope) => print_github_format(
            github_annotations::EnvelopeKind::Duplication,
            &envelope,
            ctx.root,
            target,
        ),
        Err(e) => {
            errln!("Error: failed to serialize duplication report: {e}");
            exit_invalid_input()
        }
    }
}

/// Render the CI comment / review / badge fallback arms for duplication results.
fn print_duplication_ci_comment(
    report: &DuplicationReport,
    root: &Path,
    output: OutputFormat,
    ctx: &ReportContext<'_>,
    grouping_dropped: Option<&str>,
) -> ExitCode {
    let findings = fallow_output::duplication_output::build_duplication_codeclimate::<
        EngineCloneMetadata,
    >(report, root);
    let advisory =
        baseline_advisory_text::advisory_line_for_staleness(ctx.baseline_staleness.as_ref());
    let requests = crate::requests::request_outcomes();
    let note = ci_status_note(
        None,
        advisory.as_deref(),
        ctx.gate_outcomes.as_ref(),
        requests.as_ref(),
        grouping_dropped,
    );
    print_ci_comment_format_with_status(
        "duplication",
        &findings,
        output,
        None,
        ci::pr_comment::PrCommentStatus {
            message: note.as_deref(),
            gates: &gate_outcome_text::gate_rows_for_gates(ctx.gate_outcomes.as_ref()),
            config_patterns: ctx.workspace_diagnostics,
            audit_gate: None,
            evidence: ci::pr_comment::RunEvidence::Complete,
        },
        fallow_engine::programmatic::gates::exit_code(ctx.gate_outcomes.as_ref()),
    )
    .unwrap_or_else(|| {
        errln!("Error: badge format is only supported for the health command");
        exit_invalid_input()
    })
}

/// Render grouped duplication results across all output formats.
fn print_grouped_duplication_report(
    report: &DuplicationReport,
    grouping: &DuplicationGrouping<EngineCloneMetadata>,
    ctx: &ReportContext<'_>,
    output: OutputFormat,
    resolver: &OwnershipResolver,
) -> ExitCode {
    match output {
        OutputFormat::Human => {
            human::print_grouped_duplication_human(
                report,
                grouping,
                ctx.root,
                ctx.elapsed,
                ctx.failed_parse_files,
                fallow_types::flag_set!(HumanFlags {
                    QUIET: ctx.flags.contains(ReportContextFlags::QUIET),
                    RUN_FAILS: duplication_run_fails(ctx),
                }),
            );
            ExitCode::SUCCESS
        }
        OutputFormat::Json => json::print_grouped_duplication_json(
            report,
            grouping,
            ctx.root,
            ctx.elapsed,
            &json::DuplicationJsonRender {
                package_baselines: ctx.package_baselines,
                explain: ctx.flags.contains(ReportContextFlags::EXPLAIN),
                include_fragments: ctx.flags.contains(ReportContextFlags::INCLUDE_FRAGMENTS),
                baseline_staleness: ctx.baseline_staleness,
                gate_outcomes: ctx.gate_outcomes.clone(),
                request_outcomes: crate::requests::request_outcomes(),
            },
            ctx.workspace_diagnostics,
            ctx.json_style,
        ),
        OutputFormat::Sarif => sarif::print_grouped_duplication_sarif(report, ctx.root, resolver),
        OutputFormat::CodeClimate => {
            codeclimate::print_grouped_duplication_codeclimate(report, ctx.root, resolver)
        }
        OutputFormat::PrCommentGithub
        | OutputFormat::PrCommentGitlab
        | OutputFormat::ReviewGithub
        | OutputFormat::ReviewGitlab => print_duplication_ci_comment(
            report,
            ctx.root,
            output,
            ctx,
            note_dropped_grouping(Some(grouping.mode), output),
        ),
        // The GitHub-native formats have no grouping concept, so they render
        // the ungrouped document and say so on stderr, which is the whole fix
        // for those two targets. Not because those documents have nowhere to
        // put it (both already append the gate and request lines) but because a
        // dropped grouping is a fact about the invocation, and the reader who
        // can act on it is the one reading the job log (issue #2691).
        OutputFormat::GithubAnnotations => {
            note_dropped_grouping(Some(grouping.mode), output);
            print_duplication_github_format(report, ctx, GithubTarget::Annotations)
        }
        OutputFormat::GithubSummary => {
            note_dropped_grouping(Some(grouping.mode), output);
            print_duplication_github_format(report, ctx, GithubTarget::Summary)
        }
        OutputFormat::Compact => {
            compact::print_duplication_compact(report, ctx.root);
            note_dropped_grouping(Some(grouping.mode), output);
            ExitCode::SUCCESS
        }
        OutputFormat::Markdown => {
            markdown::print_duplication_markdown(report, ctx.root);
            note_dropped_grouping(Some(grouping.mode), output);
            ExitCode::SUCCESS
        }
        OutputFormat::Badge => {
            errln!("Error: badge format is only supported for the health command");
            exit_invalid_input()
        }
    }
}

/// Dispatch a PR-comment / review CI format from precomputed CodeClimate findings.
///
/// The findings stay typed, so the legacy fingerprint that review comments carry
/// for one release reaches the renderer. A round trip through the CodeClimate
/// wire shape would drop it.
///
/// `exit_code` is the exit code that the gates of the run give. The review
/// envelope states it.
///
/// Returns `Some` with the result of the print for the four CI comment and
/// review formats. Returns `None` for each other format, so callers keep their
/// exhaustive match arms.
fn print_ci_comment_format_with_status(
    analysis: &str,
    findings: &[fallow_output::CodeClimateFinding],
    output: OutputFormat,
    conclusion: Option<fallow_output::PrDecisionConclusion>,
    status: ci::pr_comment::PrCommentStatus<'_>,
    exit_code: u8,
) -> Option<ExitCode> {
    let provider = match output {
        OutputFormat::PrCommentGithub | OutputFormat::ReviewGithub => {
            ci::pr_comment::Provider::Github
        }
        OutputFormat::PrCommentGitlab | OutputFormat::ReviewGitlab => {
            ci::pr_comment::Provider::Gitlab
        }
        _ => return None,
    };
    let exit = if matches!(
        output,
        OutputFormat::PrCommentGithub | OutputFormat::PrCommentGitlab
    ) {
        ci::pr_comment::print_pr_comment_from_codeclimate_findings(
            analysis, provider, findings, conclusion, status,
        )
    } else {
        let notes = ci::review::ReviewSummaryNotes::from_comment_status(status, exit_code);
        conclusion.map_or_else(
            || {
                ci::review::print_review_envelope_from_codeclimate_findings(
                    analysis, provider, findings, notes,
                )
            },
            |conclusion| {
                ci::review::print_review_envelope_from_codeclimate_findings_with_conclusion(
                    analysis, provider, findings, conclusion, notes,
                )
            },
        )
    };
    Some(exit)
}

/// Note on stderr that this render target dropped the requested grouping, and
/// return the mode so the rendered body can say the same thing.
///
/// The two travel together on purpose: until issue #2691 three targets printed
/// the note, six said nothing at all, and no target put the fact in what it
/// rendered.
fn note_dropped_grouping(mode: Option<&str>, output: OutputFormat) -> Option<&str> {
    if let Some(mode) = mode {
        errln!(
            "note: --group-by {mode} is not supported for {format} output, falling back to \
             ungrouped output (use --format json for the full grouped envelope)",
            format = output.flag_label()
        );
    }
    mode
}

/// The requested `--group-by` mode when this target cannot carry it, noted on
/// stderr on the way out.
fn dropped_grouping_mode<'a>(ctx: &'a ReportContext<'_>, output: OutputFormat) -> Option<&'a str> {
    note_dropped_grouping(
        ctx.group_by
            .as_ref()
            .map(grouping::OwnershipResolver::mode_label),
        output,
    )
}

/// Print health (complexity) analysis results in the configured format.
///
/// `grouping` and `group_resolver` carry per-group output produced by
/// `--group-by`:
/// - **JSON** renders the grouped envelope (`{ grouped_by, vital_signs,
///   health_score, groups: [...] }`).
/// - **Human** prints a per-group summary block (score / files / hot / p90)
///   after the project-level report.
/// - **SARIF** and **CodeClimate** tag every per-finding result with the
///   resolver-derived group key (`properties.group` for SARIF, top-level
///   `group` for CodeClimate) so CI consumers like GitHub Code Scanning
///   and GitLab Code Quality can partition findings per team / package
///   without re-parsing the project structure.
/// - **Markdown** and **GitHub summary** add a `## Health by <mode>` table
///   and one collapsible findings block per group after the project section.
/// - **Compact**, **Badge**, **GitHub annotations** and the PR comment and
///   review formats fall back to ungrouped output and emit a one-line stderr
///   note pointing at `--format json` for the richer grouped envelope.
pub(crate) fn print_health_report(
    report: &fallow_output::HealthReport,
    grouping: Option<&fallow_output::HealthGrouping>,
    group_resolver: Option<&grouping::OwnershipResolver>,
    ctx: &ReportContext<'_>,
    output: OutputFormat,
) -> ExitCode {
    match output {
        OutputFormat::Human => {
            print_health_human_report(report, grouping, ctx);
            ExitCode::SUCCESS
        }
        OutputFormat::Compact => {
            compact::print_health_compact(report, ctx.root);
            compact::print_type_aware_compact(ctx.type_aware, ctx.type_aware_scope);
            dropped_health_grouping_mode(grouping, output);
            ExitCode::SUCCESS
        }
        OutputFormat::Markdown => {
            markdown::print_health_markdown(report, ctx.root);
            if let Some(grouping) = grouping {
                markdown::print_health_grouping_markdown(grouping, ctx.root);
            }
            markdown::print_type_aware_markdown(ctx.type_aware, ctx.type_aware_scope);
            ExitCode::SUCCESS
        }
        OutputFormat::Sarif => match group_resolver {
            Some(resolver) => {
                sarif::print_grouped_health_sarif(report, ctx.root, resolver, ctx.type_aware)
            }
            None => sarif::print_health_sarif(report, ctx.root, ctx.type_aware),
        },
        OutputFormat::Json => match grouping {
            Some(grouping) => json::print_grouped_health_json(
                report,
                grouping,
                ctx.root,
                ctx.elapsed,
                ctx.flags.contains(ReportContextFlags::EXPLAIN),
                ctx.type_aware,
                ctx.workspace_diagnostics,
                ctx.json_style,
                ctx.gate_outcomes.clone(),
            ),
            None => json::print_health_json(
                report,
                ctx.root,
                ctx.elapsed,
                ctx.flags.contains(ReportContextFlags::EXPLAIN),
                ctx.type_aware,
                ctx.workspace_diagnostics,
                ctx.json_style,
                ctx.gate_outcomes.clone(),
            ),
        },
        OutputFormat::CodeClimate => match group_resolver {
            Some(resolver) => {
                codeclimate::print_grouped_health_codeclimate(report, ctx.root, resolver)
            }
            None => codeclimate::print_health_codeclimate(report, ctx.root),
        },
        OutputFormat::PrCommentGithub
        | OutputFormat::PrCommentGitlab
        | OutputFormat::ReviewGithub
        | OutputFormat::ReviewGitlab => print_health_ci_comment(
            report,
            ctx.root,
            output,
            ctx,
            dropped_health_grouping_mode(grouping, output),
        ),
        // The GitHub-native formats have no grouping concept, so they render
        // the ungrouped document and say so on stderr. There is nowhere in an
        // annotation stream or a job summary to put the fact (issue #2691).
        OutputFormat::GithubAnnotations => {
            dropped_health_grouping_mode(grouping, output);
            print_health_github_format(report, None, ctx, GithubTarget::Annotations)
        }
        // The job summary renders the grouped envelope, so it carries the
        // per-group table that `report --from` renders from a saved envelope.
        OutputFormat::GithubSummary => {
            print_health_github_format(report, grouping, ctx, GithubTarget::Summary)
        }
        OutputFormat::Badge => {
            dropped_health_grouping_mode(grouping, output);
            badge::print_health_badge(report)
        }
    }
}

/// Render health results in a GitHub-native format from the same JSON
/// envelope `--format json` serializes.
fn print_health_github_format(
    report: &fallow_output::HealthReport,
    grouping: Option<&fallow_output::HealthGrouping>,
    ctx: &ReportContext<'_>,
    target: GithubTarget,
) -> ExitCode {
    let document = match grouping {
        Some(grouping) => json::api_grouped_health_json_document(
            report,
            grouping,
            ctx.root,
            ctx.elapsed,
            ctx.flags.contains(ReportContextFlags::EXPLAIN),
            ctx.type_aware,
            ctx.workspace_diagnostics,
            ctx.gate_outcomes.clone(),
        ),
        None => json::api_health_json_document(
            report,
            ctx.root,
            ctx.elapsed,
            ctx.flags.contains(ReportContextFlags::EXPLAIN),
            ctx.type_aware,
            ctx.workspace_diagnostics,
            ctx.gate_outcomes.clone(),
        ),
    };
    match document {
        Ok(envelope) => print_github_format(
            github_annotations::EnvelopeKind::Health,
            &envelope,
            ctx.root,
            target,
        ),
        Err(e) => {
            errln!("Error: failed to serialize health report: {e}");
            exit_invalid_input()
        }
    }
}

/// Render the human-format health report, including the per-group summary block.
fn print_health_human_report(
    report: &fallow_output::HealthReport,
    grouping: Option<&fallow_output::HealthGrouping>,
    ctx: &ReportContext<'_>,
) {
    if ctx.flags.contains(ReportContextFlags::SUMMARY) {
        human::health::print_health_summary(
            report,
            ctx.elapsed,
            ctx.flags.contains(ReportContextFlags::QUIET),
            ctx.flags.contains(ReportContextFlags::SUMMARY_HEADING),
        );
        if let Some(grouping) = grouping {
            for group in fallow_output::health_groups_in_display_order(&grouping.groups) {
                sink::outln!(
                    "  {}: {} file{}, {} function{} above threshold",
                    fallow_output::display_text(&group.key),
                    group.files_analyzed,
                    plural(group.files_analyzed),
                    group.functions_above_threshold,
                    plural(group.functions_above_threshold)
                );
            }
        }
        return;
    }
    human::print_health_human(&human::PrintHealthHumanInput {
        report,
        root: ctx.root,
        elapsed: ctx.elapsed,
        flags: fallow_types::flag_set!(HumanFlags {
            QUIET: ctx.flags.contains(ReportContextFlags::QUIET),
            SHOW_EXPLAIN_TIP: ctx.flags.contains(ReportContextFlags::SHOW_EXPLAIN_TIP),
            EXPLAIN: ctx.flags.contains(ReportContextFlags::EXPLAIN),
            SKIP_SCORE_AND_TREND: ctx.flags.contains(ReportContextFlags::SKIP_SCORE_AND_TREND),
            CSS_REQUESTED: ctx.flags.contains(ReportContextFlags::CSS_REQUESTED),
            RUN_FAILS: run_fails(ctx),
        }),
        type_aware: ctx.type_aware,
        parse_degraded: &crate::gates::parse_degraded_files(ctx.root, ctx.workspace_diagnostics),
    });
    if let Some(grouping) = grouping {
        human::print_health_grouping(
            grouping,
            ctx.root,
            ctx.flags.contains(ReportContextFlags::QUIET),
        );
    }
}

/// Render the CI comment / review fallback arms for health results.
fn print_health_ci_comment(
    report: &fallow_output::HealthReport,
    root: &Path,
    output: OutputFormat,
    ctx: &ReportContext<'_>,
    grouping_dropped: Option<&str>,
) -> ExitCode {
    let findings = fallow_output::build_health_codeclimate(report, root);
    // Health's own summary is the carrier on the envelope, and the report in
    // hand is the same object, so read it from there rather than from the
    // context: a grouped render rebuilds the report but not the context.
    let advisory = baseline_advisory_text::advisory_line_for_staleness(
        report.summary.baseline_staleness.as_ref(),
    );
    let requests = crate::requests::request_outcomes();
    let note = ci_status_note(
        None,
        advisory.as_deref(),
        ctx.gate_outcomes.as_ref(),
        requests.as_ref(),
        grouping_dropped,
    );
    print_ci_comment_format_with_status(
        "health",
        &findings,
        output,
        None,
        ci::pr_comment::PrCommentStatus {
            message: note.as_deref(),
            gates: &gate_outcome_text::gate_rows_for_gates(ctx.gate_outcomes.as_ref()),
            config_patterns: ctx.workspace_diagnostics,
            audit_gate: None,
            evidence: ci::pr_comment::RunEvidence::Complete,
        },
        fallow_engine::programmatic::gates::exit_code(ctx.gate_outcomes.as_ref()),
    )
    .unwrap_or_else(|| {
        errln!("Error: badge format is only supported for the health command");
        exit_invalid_input()
    })
}

/// The requested health `--group-by` mode when this target cannot carry it.
///
/// Health threads its grouping through its own parameter rather than
/// `ReportContext::group_by`, which standalone `fallow health` leaves unset.
fn dropped_health_grouping_mode(
    grouping: Option<&fallow_output::HealthGrouping>,
    output: OutputFormat,
) -> Option<&str> {
    note_dropped_grouping(grouping.map(|grouping| grouping.mode), output)
}

/// Print cross-reference findings (duplicated code that is also dead code).
///
/// Only emits output in human format to avoid corrupting structured JSON/SARIF output.
pub(crate) fn print_cross_reference_findings(
    cross_ref: &fallow_engine::cross_reference::CrossReferenceResult,
    root: &Path,
    quiet: bool,
    output: OutputFormat,
) {
    human::print_cross_reference_findings(cross_ref, root, quiet, output);
}

/// Print export trace results.
pub(crate) fn print_export_trace(
    trace: &ExportTrace,
    format: OutputFormat,
    json_style: crate::json_style::JsonStyle,
) {
    match format {
        OutputFormat::Json => json::print_trace_json(trace, json_style),
        _ => human::print_export_trace_human(trace),
    }
}

/// Use the same completeness verdict for the process and the JSON report.
pub(crate) fn print_symbol_report(
    report: SymbolReport<'_>,
    config: &fallow_config::ResolvedConfig,
    explain: bool,
    json_style: crate::json_style::JsonStyle,
) -> ExitCode {
    let gates = report.gate_outcomes(config.type_aware.require, crate::gates::report_only());
    if matches!(config.output, OutputFormat::Json) {
        let run_id = crate::output_runtime::telemetry_analysis_run_id();
        let value = match report.to_json(gates.as_ref(), explain, run_id.as_deref()) {
            Ok(value) => value,
            Err(error) => {
                return crate::error::emit_input_error(
                    &format!("failed to build symbol report: {error}"),
                    config.output,
                );
            }
        };
        let exit = emit_report_json(value, "symbol", json_style);
        if exit != ExitCode::SUCCESS {
            return exit;
        }
    } else {
        match report {
            SymbolReport::Export(trace) => human::print_export_trace_human(trace),
            SymbolReport::Member(trace) => human::print_class_member_trace_human(trace),
            SymbolReport::Impact(impact) => human::print_symbol_impact_human(impact),
        }
    }
    ExitCode::from(fallow_engine::programmatic::gates::exit_code(
        gates.as_ref(),
    ))
}

/// Print class-member trace results (the `--trace FILE:MEMBER` fallback).
pub(crate) fn print_class_member_trace(
    trace: &fallow_engine::trace::ClassMemberTrace,
    format: OutputFormat,
    json_style: crate::json_style::JsonStyle,
) {
    match format {
        OutputFormat::Json => json::print_trace_json(trace, json_style),
        _ => human::print_class_member_trace_human(trace),
    }
}

/// Print file trace results.
pub(crate) fn print_file_trace(
    trace: &FileTrace,
    format: OutputFormat,
    json_style: crate::json_style::JsonStyle,
) {
    match format {
        OutputFormat::Json => json::print_trace_json(trace, json_style),
        _ => human::print_file_trace_human(trace),
    }
}

/// Print dependency trace results.
pub(crate) fn print_dependency_trace(
    trace: &DependencyTrace,
    format: OutputFormat,
    json_style: crate::json_style::JsonStyle,
) {
    match format {
        OutputFormat::Json => json::print_trace_json(trace, json_style),
        _ => human::print_dependency_trace_human(trace),
    }
}

/// Print `fallow trace --dependency` as human output: the dependency trace,
/// then the usage by imported name.
pub(crate) fn print_dependency_usage_trace_human(trace: &DependencyTrace, quiet: bool) {
    human::print_dependency_usage_trace_human(trace, quiet);
}

/// Print clone trace results.
pub(crate) fn print_clone_trace(
    trace: &CloneTrace,
    root: &Path,
    format: OutputFormat,
    json_style: crate::json_style::JsonStyle,
) {
    match format {
        OutputFormat::Json => json::print_trace_json(trace, json_style),
        _ => human::print_clone_trace_human(trace, root),
    }
}

/// Print impact-closure trace results. JSON only emits the structured
/// closure; human renders a short summary.
pub(crate) fn print_impact_closure_trace(
    trace: &ImpactClosureTrace,
    format: OutputFormat,
    json_style: crate::json_style::JsonStyle,
) {
    match format {
        OutputFormat::Json => json::print_trace_json(trace, json_style),
        _ => {
            sink::textln!("Impact closure for {}", trace.seed);
            print_trace_caveat(&trace.reachability_caveats, &trace.unread_sources);
            outln!(
                "  affected beyond the diff: {} file{}",
                trace.affected_not_shown.len(),
                plural(trace.affected_not_shown.len())
            );
            for gap in &trace.coordination_gap {
                sink::textln!(
                    "  coordination gap: {} consumes {}{}",
                    gap.consumer_file,
                    gap.consumed_symbols.join(", "),
                    human::traces::gap_search_hint(gap)
                );
            }
        }
    }
}

/// The `--performance` JSON document: the stage timings plus the span tree
/// and the process clock, as additive fields.
#[derive(serde::Serialize)]
struct PerformanceJson<'a> {
    #[serde(flatten)]
    timings: &'a PipelineTimings,
    spans: Vec<fallow_types::pipeline_spans::PipelineSpan>,
    #[serde(skip_serializing_if = "Option::is_none")]
    process: Option<fallow_types::pipeline_spans::ProcessTimings>,
}

/// Print pipeline performance timings.
///
/// `process` is the process clock. Only a caller that clocks every process
/// span, the report output included, passes it. Other callers pass `None`, so
/// the report never shows an unclocked span as `0.0ms`.
/// In JSON mode, outputs to stderr to avoid polluting the JSON analysis output on stdout.
pub(crate) fn print_performance(
    timings: &PipelineTimings,
    process: Option<fallow_types::pipeline_spans::ProcessTimings>,
    duplication_concurrent: bool,
    format: OutputFormat,
    json_style: crate::json_style::JsonStyle,
) {
    match format {
        OutputFormat::Json => {
            let document = PerformanceJson {
                timings,
                spans: fallow_types::pipeline_spans::pipeline_span_tree(
                    fallow_types::pipeline_spans::SpanTreeInput {
                        timings,
                        process: process.as_ref(),
                        duplication_concurrent,
                    },
                ),
                process,
            };
            match json_style.serialize(&document) {
                Ok(json) => errln!("{json}"),
                Err(e) => errln!("Error: failed to serialize timings: {e}"),
            }
        }
        _ => human::print_performance_human(timings, process.as_ref(), duplication_concurrent),
    }
}

/// Print health pipeline performance timings.
/// In JSON mode, outputs to stderr to avoid polluting the JSON analysis output on stdout.
pub(crate) fn print_health_performance(
    timings: &fallow_output::HealthTimings,
    format: OutputFormat,
    json_style: crate::json_style::JsonStyle,
) {
    match format {
        OutputFormat::Json => match json_style.serialize(timings) {
            Ok(json) => errln!("{json}"),
            Err(e) => errln!("Error: failed to serialize timings: {e}"),
        },
        _ => human::print_health_performance_human(timings),
    }
}

pub use fallow_output::build_duplication_markdown;
pub use fallow_output::build_health_markdown;
pub use fallow_output::build_markdown;
pub use fallow_output::compact_output::build_compact_lines;
pub(crate) use json::api_check_json_payload_with_config_fixable;
pub(crate) use json::{build_baseline_deltas_output, check_json_extras};
pub(crate) use sarif::{
    api_duplication_sarif_input, api_health_sarif_document, api_sarif_document,
    dead_code_sarif_document, health_sarif_document,
};

#[cfg(test)]
#[path = "mod_tests.rs"]
mod tests;

#[cfg(test)]
pub(crate) fn sink_test_guard() -> std::sync::MutexGuard<'static, ()> {
    static GUARD: std::sync::Mutex<()> = std::sync::Mutex::new(());
    GUARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}
