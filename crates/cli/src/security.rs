//! `fallow security` command: opt-in local security-candidate surface.
//!
//! The report selects candidates for verification after scope and reachability
//! checks. All formats and exit codes use the same findings.

use crate::base_worktree::BaseWorktree;
use crate::error::emit_input_error;
use crate::report::colorize::Colorize;
use crate::report::plural;
use crate::report::sink::outln;
use engine::{
    PreparedSecurity, SecurityCheckout, SecurityGate, SecurityHost, SecurityOutput,
    SecurityOutputConfig, SecurityRun, build_blind_spots_output, run_security, security_kind_key,
    unresolved_callee_diagnostics, unresolved_callee_expression_label,
    unresolved_callee_reason_label,
};
use fallow_config::OutputFormat;
use fallow_engine::dead_code::{
    security_catalogue_title, security_rule_id as canonical_security_rule_id,
};
use fallow_engine::programmatic::{AnalysisOptions, ProgrammaticError, security as engine};
use fallow_engine::workspace_scope::WorkspaceScope;
pub use fallow_output::security_output::SecurityGateMode;
pub use fallow_output::{
    SecurityBlindSpotsOutput, SecurityGateVerdict, SecuritySchemaVersion, SecuritySurvivor,
    SecuritySurvivorsOutput, SecurityVerifierVerdict, SecurityVerifierVerdictStatus,
};
use fallow_types::discover::DiscoveredFile;
use fallow_types::envelope::{ElapsedMs, ToolVersion};
use fallow_types::results::{
    SecurityDeadCodeKind, SecurityFinding, SecurityFindingKind, SecurityRuntimeContext,
    SecurityRuntimeState, SecuritySeverity, SecurityUnresolvedCalleeDiagnostic, TraceHop,
    TraceHopRole,
};
use rustc_hash::FxHashSet;
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

#[path = "security_human.rs"]
mod human;
use human::{
    dead_code_hint, is_server_only_leak, render_human, render_human_summary, runtime_hint_text,
    source_reachability_hint,
};
#[cfg(test)]
use human::{gate_human_header, hop_role_label};
#[path = "security_sarif.rs"]
mod sarif;
#[path = "security_survivors_human.rs"]
mod survivors_human;
use survivors_human::render_survivors_human;

pub use sarif::build_security_sarif;
use sarif::render_sarif;
#[cfg(test)]
use sarif::{SourceLines, sarif_location};

/// CLI parser mode for `fallow security --gate <mode>`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum SecurityGateArg {
    /// Fail when the change introduces a new security-sink candidate on a
    /// changed line.
    New,
    /// Fail when a candidate becomes runtime-reachable from an entry point in
    /// head but the matching candidate was not runtime-reachable in base.
    NewlyReachable,
}

impl SecurityGateArg {
    #[must_use]
    pub const fn into_mode(self) -> SecurityGateMode {
        match self {
            Self::New => SecurityGateMode::New,
            Self::NewlyReachable => SecurityGateMode::NewlyReachable,
        }
    }
}

fallow_types::flag_set! {
    /// Flags for `SecurityOptions`.
    pub struct SecurityFlags {
        /// Disable the extraction cache.
        NO_CACHE,
        /// Suppress progress output.
        QUIET,
        ALLOW_REMOTE_EXTENDS,
        /// Exit with code 1 when candidates are found.
        FAIL_ON_FINDINGS,
        /// Show a compact human summary instead of per-finding detail.
        SUMMARY,
        /// Apply the shared `--diff-file` / `--diff-stdin` line filter.
        USE_SHARED_DIFF_INDEX,
        /// Include unverified matches from all enabled categories.
        CANDIDATES,
        /// `--surface`: include the top-level attack-surface inventory in JSON.
        SURFACE,
        /// Include security-specific `_meta` in JSON output.
        EXPLAIN,
    }
}

/// Options for `fallow security`, mirroring the global CLI flags it honors.
pub struct SecurityOptions<'a> {
    /// Rule codes selected before baselines and gates.
    pub selection: fallow_types::finding_filter_set::Selection<fallow_types::rules::RuleSet>,
    /// Project root.
    pub root: &'a Path,
    /// The run of the command line: the config file and the settings.
    pub run: &'a fallow_engine::resolved_run::ResolvedRun,
    /// Output format.
    pub output: OutputFormat,
    /// Presentation style for JSON output.
    pub json_style: crate::json_style::JsonStyle,
    /// Flags for this request.
    pub(crate) flags: SecurityFlags,
    /// Resolved thread-pool size.
    pub threads: usize,
    /// Write SARIF to a sidecar file in addition to the primary output.
    pub sarif_file: Option<&'a Path>,
    /// `--changed-since <ref>`: scope findings to files changed since the ref.
    pub changed_since: Option<&'a str>,
    /// `--workspace <patterns...>`: scope findings to selected workspace roots.
    pub workspace: Option<&'a [String]>,
    /// `--changed-workspaces <ref>`: scope to workspaces with changed files.
    pub changed_workspaces: Option<&'a str>,
    /// `--file <PATH>`: scope findings to selected files or trace hops.
    pub file: &'a [PathBuf],
    /// Positional path scope joins workspace roots and intersects diff filters.
    pub scope: Option<PathBuf>,
    /// `--gate <mode>`: opt-in regression gate. `new` requires a diff source and
    /// reports candidates introduced in changed lines. `newly-reachable`
    /// requires `--changed-since <ref>` and reports candidates newly reachable
    /// from runtime entry points.
    pub gate: Option<SecurityGateMode>,
    /// Paid local runtime-coverage sidecar input.
    pub runtime_coverage: Option<&'a Path>,
    /// Threshold for hot-path classification when `--runtime-coverage` is set.
    pub min_invocations_hot: u64,
}

/// Options for `fallow security survivors`.
pub struct SecuritySurvivorsOptions<'a> {
    /// Output format.
    pub output: OutputFormat,
    /// Presentation style for JSON output.
    pub json_style: crate::json_style::JsonStyle,
    /// Raw `fallow security --format json` candidate file.
    pub candidates: &'a Path,
    /// Verifier verdict JSON file.
    pub verdicts: &'a Path,
    /// Exit with code 2 when any candidate lacks a matching verdict.
    pub require_verdict_for_each_candidate: bool,
}

/// Run `fallow security survivors`.
pub fn run_survivors(opts: &SecuritySurvivorsOptions<'_>) -> ExitCode {
    if let Err(code) = validate_derived_security_output(opts.output, "survivors") {
        return code;
    }
    let output = match build_survivors_output(opts) {
        Ok(output) => output,
        Err(message) => return emit_input_error(&message, opts.output),
    };
    match render_survivors_output(opts.output, opts.json_style, &output) {
        Ok(rendered) => {
            outln!("{rendered}");
            ExitCode::SUCCESS
        }
        Err(message) => emit_json_error(&message, opts.json_style),
    }
}

/// Run `fallow security blind-spots`.
pub fn run_blind_spots(opts: &SecurityOptions<'_>) -> ExitCode {
    if let Err(code) = validate_derived_security_output(opts.output, "blind-spots") {
        return code;
    }
    let SecurityRun {
        output: security_output,
        ..
    } = match build_security_command_output(opts) {
        Ok(output) => output,
        Err(code) => return code,
    };
    let output = build_blind_spots_output(&security_output);
    // A clean run reports zero findings (#1650).
    crate::run_facts::observe(|facts| {
        facts.note_result_count(output.summary.unresolved_callee_sites);
    });
    match render_blind_spots_output(opts.output, opts.json_style, &output) {
        Ok(rendered) => {
            outln!("{rendered}");
            ExitCode::SUCCESS
        }
        Err(message) => emit_json_error(&message, opts.json_style),
    }
}

/// Run `fallow security`. Exits 0 unless `--fail-on-findings` is set and
/// findings exist, or a finding's security rule resolves to `error` for its
/// path (top-level `rules` or a matching `overrides` entry). The rules default
/// to `off` and the command raises them to `warn`, so the common case is
/// advisory. Unsupported output formats exit 2.
pub fn run(opts: &SecurityOptions<'_>) -> ExitCode {
    let SecurityRun {
        mut output,
        exit_code,
    } = match build_security_command_output(opts) {
        Ok(output) => output,
        Err(code) => return code,
    };
    crate::run_facts::observe(|facts| facts.note_result_count(output.security_findings.len()));

    crate::report::config_pattern_text::print_section_stderr_notes(
        &output.workspace_diagnostics,
        opts.output,
        opts.flags.contains(SecurityFlags::QUIET),
    );
    if let Err(code) = maybe_write_security_sarif(opts, &output) {
        return code;
    }
    // The envelope was assembled before the SARIF write, so its
    // `request_outcomes` predates the entry that write records. Re-read it here,
    // which is the one point where the artefact's fate is known and the report
    // has not yet been rendered (issue #2734).
    output.request_outcomes = crate::requests::request_outcomes();
    crate::json_file::write_rendered(|style| render_json_with_style(&output, style));

    let rendered = match render_security_output(opts, &output) {
        Ok(rendered) => rendered,
        Err(code) => return code,
    };
    // The annotation stream is legitimately empty on a clean run; other
    // formats always render at least a headline.
    if !rendered.is_empty() || !matches!(opts.output, OutputFormat::GithubAnnotations) {
        outln!("{rendered}");
    }
    ExitCode::from(exit_code)
}

/// Benchmark hook for the production security analysis and JSON rendering
/// pipeline. This is not a supported API.
#[doc(hidden)]
pub fn benchmark_security_json(root: &Path, threads: usize) -> Result<(usize, usize), ExitCode> {
    let run =
        crate::cli_production::benchmark_run(root, fallow_config::CommandKind::Security, threads)?;
    let files: &[PathBuf] = &[];
    let opts = SecurityOptions {
        selection: fallow_types::finding_filter_set::Selection::default(),
        root,
        run: &run,
        output: OutputFormat::Json,
        json_style: crate::json_style::JsonStyle::Compact,
        flags: fallow_types::flag_set!(SecurityFlags {
            NO_CACHE: true,
            QUIET: true,
            USE_SHARED_DIFF_INDEX: true,
        }),
        threads,
        sarif_file: None,
        changed_since: None,
        workspace: None,
        changed_workspaces: None,
        file: files,
        scope: None,
        gate: None,
        runtime_coverage: None,
        min_invocations_hot: crate::DEFAULT_MIN_INVOCATIONS_HOT,
    };
    let SecurityRun { output, .. } = build_security_command_output(&opts)?;
    let finding_count = output.security_findings.len();
    let rendered = render_security_output(&opts, &output)?;
    Ok((finding_count, rendered.len()))
}

/// Self-contained candidate and verdict files for the survivors benchmark.
/// This is not a supported API.
#[doc(hidden)]
pub struct SecuritySurvivorsBenchmarkCorpus {
    _temp_dir: tempfile::TempDir,
    candidates: PathBuf,
    verdicts: PathBuf,
}

/// Build the security candidates and explicit verifier inputs outside the
/// timed survivors benchmark. This is not a supported API.
#[doc(hidden)]
pub fn create_security_survivors_benchmark_corpus(
    root: &Path,
    threads: usize,
) -> Result<SecuritySurvivorsBenchmarkCorpus, ExitCode> {
    let run =
        crate::cli_production::benchmark_run(root, fallow_config::CommandKind::Security, threads)?;
    let files: &[PathBuf] = &[];
    let opts = SecurityOptions {
        selection: fallow_types::finding_filter_set::Selection::default(),
        root,
        run: &run,
        output: OutputFormat::Json,
        json_style: crate::json_style::JsonStyle::Compact,
        flags: fallow_types::flag_set!(SecurityFlags {
            NO_CACHE: true,
            QUIET: true,
            USE_SHARED_DIFF_INDEX: true,
            CANDIDATES: true,
        }),
        threads,
        sarif_file: None,
        changed_since: None,
        workspace: None,
        changed_workspaces: None,
        file: files,
        scope: None,
        gate: None,
        runtime_coverage: None,
        min_invocations_hot: crate::DEFAULT_MIN_INVOCATIONS_HOT,
    };
    let SecurityRun { output, .. } = build_security_command_output(&opts)?;
    write_security_survivors_benchmark_corpus(&output)
        .map_err(|message| emit_input_error(&message, OutputFormat::Json))
}

fn write_security_survivors_benchmark_corpus(
    output: &SecurityOutput,
) -> Result<SecuritySurvivorsBenchmarkCorpus, String> {
    let temp_dir = tempfile::tempdir()
        .map_err(|err| format!("Failed to create survivors benchmark corpus: {err}"))?;
    let candidates = temp_dir.path().join("candidates.json");
    let verdicts = temp_dir.path().join("verdicts.json");
    let candidate_json = render_json_with_style(output, crate::json_style::JsonStyle::Compact)?;
    std::fs::write(&candidates, candidate_json)
        .map_err(|err| format!("Failed to write survivors benchmark candidates: {err}"))?;

    let verdicts_json: Vec<_> = output
        .security_findings
        .iter()
        .enumerate()
        .map(|(index, finding)| SecurityVerifierVerdict {
            schema_version: "fallow-security-verdict/v1".to_owned(),
            finding_id: finding.finding_id.clone(),
            verdict: match index % 3 {
                0 => SecurityVerifierVerdictStatus::Survivor,
                1 => SecurityVerifierVerdictStatus::Dismissed,
                _ => SecurityVerifierVerdictStatus::NeedsHumanReview,
            },
            reason: Some(format!("benchmark-verdict-{index}")),
            rationale: Some("stable benchmark verifier rationale".to_owned()),
            confidence: Some("high".to_owned()),
            impact: Some("benchmark impact".to_owned()),
            fix_direction: Some("benchmark fix direction".to_owned()),
        })
        .collect();
    let verdicts_json = serde_json::to_vec(&serde_json::json!({
        "schema_version": "fallow-security-verdicts/v1",
        "verdicts": verdicts_json,
    }))
    .map_err(|err| format!("Failed to serialize survivors benchmark verdicts: {err}"))?;
    std::fs::write(&verdicts, verdicts_json)
        .map_err(|err| format!("Failed to write survivors benchmark verdicts: {err}"))?;

    Ok(SecuritySurvivorsBenchmarkCorpus {
        _temp_dir: temp_dir,
        candidates,
        verdicts,
    })
}

/// Benchmark the production candidate/verdict loaders, join, and compact JSON
/// serializer against a self-contained corpus. This is not a supported API.
#[doc(hidden)]
pub fn benchmark_security_survivors_json(
    corpus: &SecuritySurvivorsBenchmarkCorpus,
) -> Result<(usize, usize, usize, usize, usize), String> {
    let opts = SecuritySurvivorsOptions {
        output: OutputFormat::Json,
        json_style: crate::json_style::JsonStyle::Compact,
        candidates: &corpus.candidates,
        verdicts: &corpus.verdicts,
        require_verdict_for_each_candidate: true,
    };
    let output = build_survivors_output(&opts)?;
    let rendered = render_survivors_output(opts.output, opts.json_style, &output)?;
    Ok((
        output.summary.survivors,
        output.summary.dismissed,
        output.summary.needs_human_review,
        output.summary.unverdicted,
        rendered.len(),
    ))
}

/// Production blind-spots output retained for benchmark contract assertions.
/// This is not a supported API.
#[doc(hidden)]
pub struct SecurityBlindSpotsBenchmarkResult {
    /// Derived production output before compact serialization.
    pub output: SecurityBlindSpotsOutput,
    /// Compact serialized output size.
    pub rendered_bytes: usize,
}

/// Benchmark unresolved-callee normalization, blind-spot grouping, and compact
/// JSON serialization without reading the project root. This is not a
/// supported API.
#[doc(hidden)]
#[expect(
    clippy::expect_used,
    reason = "benchmark hook; a serialization failure must stop the benchmark"
)]
pub fn benchmark_security_blind_spots_json(
    root: &Path,
    diagnostics: &[SecurityUnresolvedCalleeDiagnostic],
) -> SecurityBlindSpotsBenchmarkResult {
    let normalized = unresolved_callee_diagnostics(diagnostics, root);
    let output = SecurityOutput {
        gate_outcomes: None,
        request_outcomes: None,
        schema_version: SecuritySchemaVersion::V1,
        version: ToolVersion(env!("CARGO_PKG_VERSION").to_owned()),
        elapsed_ms: ElapsedMs(0),
        config: SecurityOutputConfig {
            severity_overrides: std::collections::BTreeMap::new(),
            rules: std::collections::BTreeMap::new(),
            candidates: Vec::new(),
        },
        meta: None,
        gate: None,
        workspace_diagnostics: Vec::new(),
        security_findings: Vec::new(),
        attack_surface: None,
        unresolved_edge_files: 0,
        unresolved_callee_sites: diagnostics.len(),
        unresolved_callee_diagnostics: normalized,
    };
    let output = build_blind_spots_output(&output);
    let rendered = render_blind_spots_output(
        OutputFormat::Json,
        crate::json_style::JsonStyle::Compact,
        &output,
    )
    .expect("blind-spots benchmark output serializes");
    SecurityBlindSpotsBenchmarkResult {
        output,
        rendered_bytes: rendered.len(),
    }
}

pub fn validate_security_output(output: OutputFormat) -> Result<(), ExitCode> {
    if matches!(
        output,
        OutputFormat::Human
            | OutputFormat::Json
            | OutputFormat::Sarif
            | OutputFormat::CodeClimate
            | OutputFormat::GithubAnnotations
            | OutputFormat::GithubSummary
    ) {
        Ok(())
    } else {
        Err(emit_input_error(
            "fallow security supports --format human, json, sarif, codeclimate, github-annotations, or github-summary only.",
            output,
        ))
    }
}

pub fn validate_derived_security_output(
    output: OutputFormat,
    subcommand: &'static str,
) -> Result<(), ExitCode> {
    if matches!(output, OutputFormat::Human | OutputFormat::Json) {
        Ok(())
    } else {
        Err(emit_input_error(
            &format!("fallow security {subcommand} supports --format human or json only."),
            output,
        ))
    }
}

/// Write the SARIF document `--sarif-file` asked for, and record what became of
/// that request either way.
///
/// This command's writer exits 2 on failure, unlike the dead-code family's,
/// which warns and continues. The failure is still recorded before the exit: one
/// writer per reason token means the error document and the entry can never
/// state different causes, and a reader of the record does not have to know
/// which command produced it.
fn maybe_write_security_sarif(
    opts: &SecurityOptions<'_>,
    output: &SecurityOutput,
) -> Result<(), ExitCode> {
    let Some(path) = opts.sarif_file else {
        return Ok(());
    };
    match write_sarif_file(output, opts.root, path) {
        Ok(()) => {
            crate::requests::record_sarif_file_applied(path);
            Ok(())
        }
        Err(failure) => {
            let message = failure.message(path);
            crate::requests::record_sarif_file_failure(path, failure.reason(), message.clone());
            Err(emit_input_error(&message, opts.output))
        }
    }
}

/// Render the report for the selected format. A JSON serialization failure
/// returns the error envelope and exit code 2, as other commands do.
fn render_security_output(
    opts: &SecurityOptions<'_>,
    output: &SecurityOutput,
) -> Result<String, ExitCode> {
    let rendered = match opts.output {
        OutputFormat::Json if opts.flags.contains(SecurityFlags::SUMMARY) => {
            render_json_summary_with_style(output, opts.json_style)
        }
        OutputFormat::Json => render_json_with_style(output, opts.json_style),
        OutputFormat::Sarif => Ok(render_sarif(output, opts.root)),
        OutputFormat::CodeClimate => {
            let envelope = serde_json::json!({"security_findings": output.security_findings, "config": output.config});
            let mut rows = crate::report::codeclimate::annotation_codeclimate_findings(
                crate::report::github_annotations::EnvelopeKind::Security,
                &envelope,
                opts.root,
                crate::runtime_support::ConfigFlags::default(),
                None,
            );
            crate::report::codeclimate::rebase_codeclimate_paths(&mut rows);
            serde_json::to_string_pretty(&fallow_output::codeclimate_findings_to_value(&rows))
                .map_err(|error| error.to_string())
        }
        OutputFormat::GithubAnnotations | OutputFormat::GithubSummary => {
            Ok(render_security_github(opts, output))
        }
        _ if opts.flags.contains(SecurityFlags::SUMMARY) => Ok(render_human_summary(output)),
        _ => Ok(render_human(output)),
    };
    rendered.map_err(|message| emit_json_error(&message, opts.json_style))
}

fn emit_json_error(message: &str, json_style: crate::json_style::JsonStyle) -> ExitCode {
    crate::error::emit_input_error_with_style(message, OutputFormat::Json, json_style)
}

/// Render security candidates in a GitHub-native format from the same JSON
/// envelope `--format json` serializes. Annotations are a net-new surface at
/// `::notice` level (the bundled action's jq layer has no security
/// annotations); the summary ports `summary-security.jq`.
fn render_security_github(opts: &SecurityOptions<'_>, output: &SecurityOutput) -> String {
    let Ok(envelope) = fallow_output::serialize_security_json_output(
        output.clone(),
        crate::output_runtime::telemetry_analysis_run_id().as_deref(),
    ) else {
        return String::new();
    };
    let options = crate::report::github::resolve_render_options(opts.root);
    if matches!(opts.output, OutputFormat::GithubSummary) {
        let links = crate::report::github_summary::LinkContext::from_env(&options.rebase);
        crate::report::github_summary::render_summary(
            crate::report::github_annotations::EnvelopeKind::Security,
            &envelope,
            &links,
        )
    } else {
        crate::report::github_annotations::render_annotations(
            crate::report::github_annotations::EnvelopeKind::Security,
            &envelope,
            &options,
        )
    }
}

/// JSON: the `SecurityOutput` envelope, pretty-printed.
#[must_use]
#[cfg(test)]
fn render_json(output: &SecurityOutput) -> String {
    render_json_with_style(output, crate::json_style::JsonStyle::Compact)
        .expect("security output serializes")
}

fn render_json_with_style(
    output: &SecurityOutput,
    json_style: crate::json_style::JsonStyle,
) -> Result<String, String> {
    fallow_output::serialize_security_json_output(
        output.clone(),
        crate::output_runtime::telemetry_analysis_run_id().as_deref(),
    )
    .and_then(|value| json_style.serialize_report(value))
    .map_err(|err| format!("failed to serialize security output: {err}"))
}

/// JSON summary: compact aggregate payload without per-finding arrays.
#[must_use]
#[cfg(test)]
fn render_json_summary(output: &SecurityOutput) -> String {
    render_json_summary_with_style(output, crate::json_style::JsonStyle::Compact)
        .expect("security output serializes")
}

fn render_json_summary_with_style(
    output: &SecurityOutput,
    json_style: crate::json_style::JsonStyle,
) -> Result<String, String> {
    fallow_output::serialize_security_summary_json_output(output, None)
        .and_then(|value| json_style.serialize_report(value))
        .map_err(|err| format!("failed to serialize security summary output: {err}"))
}

fn render_survivors_output(
    output_format: OutputFormat,
    json_style: crate::json_style::JsonStyle,
    output: &SecuritySurvivorsOutput,
) -> Result<String, String> {
    match output_format {
        OutputFormat::Json => render_survivors_json_with_style(output, json_style),
        _ => Ok(render_survivors_human(output)),
    }
}

#[must_use]
#[cfg(test)]
fn render_survivors_json(output: &SecuritySurvivorsOutput) -> String {
    render_survivors_json_with_style(output, crate::json_style::JsonStyle::Compact)
        .expect("security output serializes")
}

fn render_survivors_json_with_style(
    output: &SecuritySurvivorsOutput,
    json_style: crate::json_style::JsonStyle,
) -> Result<String, String> {
    fallow_output::serialize_security_survivors_json_output(output.clone())
        .and_then(|value| json_style.serialize_report(value))
        .map_err(|err| format!("failed to serialize security survivors output: {err}"))
}

fn push_survivor_group(
    out: &mut String,
    title: &str,
    survivors: &BTreeMap<String, SecuritySurvivor>,
) {
    if survivors.is_empty() {
        return;
    }
    let _ = writeln!(out, "\n{title}:");
    for survivor in survivors.values() {
        let path = survivor.candidate.path.to_string_lossy().replace('\\', "/");
        let line = survivor.candidate.line;
        let category = survivor
            .candidate
            .category
            .as_deref()
            .unwrap_or_else(|| security_kind_key(survivor.candidate.kind));
        let _ = writeln!(
            out,
            "- {}:{} ({}) [{}]",
            path, line, category, survivor.finding_id
        );
        if let Some(reason) = survivor.reason.as_ref().or(survivor.rationale.as_ref()) {
            let _ = writeln!(out, "  reason: {reason}");
        }
        if let Some(impact) = &survivor.impact {
            let _ = writeln!(out, "  impact: {impact}");
        }
        if let Some(fix_direction) = &survivor.fix_direction {
            let _ = writeln!(out, "  fix direction: {fix_direction}");
        }
        out.push_str("  Next: review the original candidate evidence before editing code.\n");
    }
}

fn render_blind_spots_output(
    output_format: OutputFormat,
    json_style: crate::json_style::JsonStyle,
    output: &SecurityBlindSpotsOutput,
) -> Result<String, String> {
    match output_format {
        OutputFormat::Json => render_blind_spots_json_with_style(output, json_style),
        _ => Ok(render_blind_spots_human(output)),
    }
}

#[must_use]
#[cfg(test)]
fn render_blind_spots_json(output: &SecurityBlindSpotsOutput) -> String {
    render_blind_spots_json_with_style(output, crate::json_style::JsonStyle::Compact)
        .expect("security output serializes")
}

fn render_blind_spots_json_with_style(
    output: &SecurityBlindSpotsOutput,
    json_style: crate::json_style::JsonStyle,
) -> Result<String, String> {
    fallow_output::serialize_security_blind_spots_json_output(output.clone())
        .and_then(|value| json_style.serialize_report(value))
        .map_err(|err| format!("failed to serialize security blind-spots output: {err}"))
}

#[must_use]
fn render_blind_spots_human(output: &SecurityBlindSpotsOutput) -> String {
    let mut out = String::new();
    let callee_count = output.summary.unresolved_callee_sites;
    let edge_count = output.summary.unresolved_edge_files;
    if callee_count == 0 && edge_count == 0 {
        out.push_str("Security blind spots: no unresolved security edges or callees found.\n");
        return out;
    }

    let _ = writeln!(
        out,
        "Security blind spots: {callee_count} unresolved callee{} and {edge_count} unresolved client import edge{}.",
        plural(callee_count),
        plural(edge_count)
    );
    out.push_str("A non-zero blind-spot count means fallow may have missed security candidates behind dynamic code shapes.\n");

    for group in &output.groups {
        let reason = unresolved_callee_reason_label(group.reason);
        let expression = unresolved_callee_expression_label(group.expression_kind);
        let _ = writeln!(
            out,
            "\n{} Blind spot: {reason} / {expression}, {} sampled site{}.",
            "[I]".blue().bold(),
            group.sampled_count,
            plural(group.sampled_count)
        );
        for file in group.files.iter().take(3) {
            let _ = writeln!(out, "  {} ({})", file.path, file.sampled_count);
        }
        let _ = writeln!(out, "  Next: {}", group.suggestion);
    }

    out
}

/// Why a `--sarif-file` write did not happen on this command.
///
/// The reason tokens match the ones `check::output` records for the same two
/// failures, so a consumer reading `request_outcomes["sarif-file"].reason` gets
/// one vocabulary whichever command wrote the file. The prose is unchanged from
/// what this command has always printed.
#[derive(Debug)]
enum SecuritySarifWriteFailure {
    /// The target's directory could not be created, so nothing was written.
    DirectoryCreate { error: String },
    /// The directory exists and the document still could not be written there.
    Write { error: String },
}

impl SecuritySarifWriteFailure {
    const fn reason(&self) -> &'static str {
        match self {
            Self::DirectoryCreate { .. } => "directory-create-failed",
            Self::Write { .. } => "write-failed",
        }
    }

    fn message(&self, path: &Path) -> String {
        let path = path.display();
        match self {
            Self::DirectoryCreate { error } => {
                format!("Failed to create directory for SARIF file {path}: {error}")
            }
            Self::Write { error } => format!("Failed to write SARIF file {path}: {error}"),
        }
    }
}

fn write_sarif_file(
    output: &SecurityOutput,
    root: &Path,
    path: &Path,
) -> Result<(), SecuritySarifWriteFailure> {
    fallow_engine::write_guard::write_file(
        path,
        render_sarif(output, root).as_bytes(),
        fallow_engine::write_guard::WriteTarget::Path,
    )
    .map_err(|err| {
        if err.is_directory() {
            SecuritySarifWriteFailure::DirectoryCreate {
                error: err.to_string(),
            }
        } else {
            SecuritySarifWriteFailure::Write {
                error: err.to_string(),
            }
        }
    })
}

impl SecurityCheckout for BaseWorktree {
    fn path(&self) -> &Path {
        self.path()
    }
}

impl SecurityHost for SecurityOptions<'_> {
    fn changed_files(
        &self,
        files: &[DiscoveredFile],
    ) -> Result<Option<FxHashSet<PathBuf>>, ProgrammaticError> {
        let changed = self
            .changed_since
            .and_then(|git_ref| crate::requests::resolve_changed_since(self.root, git_ref));
        crate::requests::measure_changed_since_scope(files);
        Ok(changed)
    }

    fn workspace_scope(
        &self,
        root: &Path,
        config: &fallow_config::ResolvedConfig,
        base: bool,
    ) -> Result<Option<WorkspaceScope>, ProgrammaticError> {
        crate::check::filtering::resolve_workspace_scope(
            root,
            self.workspace,
            if base { None } else { self.changed_workspaces },
            &config.workspace_patterns,
            &config.ignore_workspaces,
            self.output,
        )
        .map_err(|_| {
            ProgrammaticError::new("workspace selection failed", 2)
                .with_code("FALLOW_ALREADY_REPORTED")
        })
    }

    fn note_graph_structure(&self, modules: usize, edges: usize) {
        crate::run_facts::observe(|facts| facts.note_graph_structure_counts(modules, edges));
    }

    fn note_health(&self, report: &fallow_output::HealthReport, coverage_gaps: bool) {
        crate::run_facts::observe(|facts| {
            if coverage_gaps && report.findings.is_empty() {
                facts.note_findings_present(true);
            } else {
                facts.note_result_count(report.findings.len());
            }
            facts.note_analysis_scale(
                Some(report.summary.files_analyzed),
                Some(report.summary.functions_analyzed),
            );
        });
    }

    fn request_outcomes(&self) -> Option<fallow_output::RequestOutcomes> {
        crate::requests::request_outcomes()
    }

    fn resolve_base(
        &self,
        head: &fallow_engine::resolved_run::ResolvedRun,
        side: fallow_engine::resolved_run::BaseSide,
    ) -> Result<fallow_engine::resolved_run::ResolvedRun, ProgrammaticError> {
        crate::cli_production::base_copy_run(head, side)
            .map_err(|message| ProgrammaticError::new(message, 2))
    }

    fn checkout(
        &self,
        root: &Path,
        base_ref: &str,
        sha: &str,
        patterns: &[String],
    ) -> Option<Box<dyn SecurityCheckout>> {
        Some(Box::new(BaseWorktree::create(
            root,
            base_ref,
            Some(sha),
            patterns,
        )?))
    }
}

fn build_security_command_output(opts: &SecurityOptions<'_>) -> Result<SecurityRun, ExitCode> {
    validate_security_output(opts.output)?;
    let options = engine::SecurityOptions {
        selection: opts.selection,
        analysis: AnalysisOptions {
            threads: Some(opts.threads),
            no_cache: opts.flags.contains(SecurityFlags::NO_CACHE),
            allow_remote_extends: opts.flags.contains(SecurityFlags::ALLOW_REMOTE_EXTENDS),
            explain: opts.flags.contains(SecurityFlags::EXPLAIN),
            workspace: opts.workspace.map(<[_]>::to_vec),
            changed_workspaces: opts.changed_workspaces.map(str::to_owned),
            ..AnalysisOptions::default()
        },
        max_file_size_mb: None,
        flags: {
            use engine::SecurityFlags as Flags;
            fallow_types::flag_set!(Flags {
                FAIL_ON_FINDINGS: opts.flags.contains(SecurityFlags::FAIL_ON_FINDINGS),
                CANDIDATES: opts.flags.contains(SecurityFlags::CANDIDATES),
                SURFACE: opts.flags.contains(SecurityFlags::SURFACE),
                REPORT_ONLY: crate::gates::report_only()
                    || (opts.gate.is_none() && crate::gates::findings_gate_disabled()),
            })
        },
        file: crate::path_util::resolve_file_inputs(
            opts.root,
            opts.file,
            opts.flags.contains(SecurityFlags::QUIET),
        ),
        scope: opts.scope.clone(),
        gate: opts.gate,
        runtime: opts.runtime_coverage.map(|path| engine::SecurityRuntime {
            coverage: fallow_engine::health::RuntimeCoverageOptions {
                path: path.to_owned(),
                min_invocations_hot: opts.min_invocations_hot,
                min_observation_volume: None,
                low_traffic_threshold: None,
            },
            provider: &crate::ext_dispatch::ExtensionCoverageProvider,
        }),
    };
    let diff = opts
        .flags
        .contains(SecurityFlags::USE_SHARED_DIFF_INDEX)
        .then(crate::report::ci::diff_filter::shared_diff_index)
        .flatten();
    run_security(PreparedSecurity {
        options: &options,
        run: opts.run,
        changed_since: opts.changed_since,
        diff,
        host: opts,
    })
    .map_err(|err| {
        if err.code.as_deref() == Some("FALLOW_ALREADY_REPORTED") {
            return ExitCode::from(err.exit_code);
        }
        crate::error::emit_error(
            &err.message,
            crate::exit_codes::ErrorExitCode::passthrough(err.exit_code),
            opts.output,
        )
    })
}

fn build_survivors_output(
    opts: &SecuritySurvivorsOptions<'_>,
) -> Result<SecuritySurvivorsOutput, String> {
    engine::run_survivors(&engine::SecuritySurvivorsOptions {
        candidates: opts.candidates,
        verdicts: opts.verdicts,
        note_result_count: Some(&|count| {
            crate::run_facts::observe(|facts| facts.note_result_count(count));
        }),
        require_verdict_for_each_candidate: opts.require_verdict_for_each_candidate,
    })
    .map_err(|err| err.message)
}

#[cfg(test)]
#[path = "security_tests.rs"]
mod tests;
