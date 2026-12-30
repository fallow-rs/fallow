use crate::check::CheckResultFlags;
use crate::check::PrintCheckFlags;
use crate::combined::CombinedFlags;
use crate::duplication::{DuplicationRenderFlags, DuplicationResultFlags};
use crate::exit_codes::INVALID_INPUT;
use crate::health::HealthPrintFlags;
use crate::report::sink::outln;
use fallow_engine::duplication::EngineCloneMetadata;
use fallow_engine::health::HealthGateFlags;
use std::io::IsTerminal;
use std::path::Path;
use std::process::ExitCode;

use crate::report::colorize::Colorize;
use fallow_config::OutputFormat;
use fallow_output::CodeClimateFinding;
use fallow_output::combined_output::{CombinedCheckJsonSection, CombinedJsonOutputInput};
use fallow_output::duplication_output::DuplicationReportPayload;

use crate::check::CheckResult;
use crate::duplication::DuplicationResult;
use crate::error::emit_input_error;
use crate::health::HealthResult;
use crate::regression;
use crate::report;

use super::CombinedOptions;
use super::orientation::{
    is_non_production_path, print_entry_point_summary, print_orientation_header,
};

/// Render the sections and return the gates that determine the exit code.
/// A report error takes priority over any gate verdict.
pub(super) fn print_combined_report(
    opts: &CombinedOptions<'_>,
    check_result: Option<&CheckResult>,
    duplication_result: Option<&DuplicationResult>,
    health_result: Option<&HealthResult>,
    total_elapsed: std::time::Duration,
) -> Result<Option<fallow_output::GateOutcomes>, ExitCode> {
    let config = check_result
        .map(|r| &r.config)
        .or_else(|| health_result.map(|r| &r.config))
        .or_else(|| duplication_result.map(|r| &r.config));
    let codeowners = config.and_then(crate::codeowners::CodeOwnersPath::of);
    let workspace_patterns = config.map_or(&[][..], |c| c.workspace_patterns.as_slice());
    let empty_ignores = fallow_config::IgnoreWorkspacesMatcher::empty();
    let ignore_workspaces = config.map_or(&empty_ignores, |c| &c.ignore_workspaces);
    let resolver = crate::build_ownership_resolver(
        opts.group_by,
        opts.root,
        codeowners,
        workspace_patterns,
        ignore_workspaces,
        opts.output,
    )?;
    print_section_ignore_list_notes(opts, check_result, duplication_result, health_result);
    record_unjudged_baselines(opts, check_result, duplication_result, health_result);
    if let Some(sarif_path) = opts.sarif_file {
        let sarif = build_combined_sarif(check_result, duplication_result, health_result);
        report::sarif::write_sarif_document_to_file(
            sarif_path,
            opts.flags.contains(CombinedFlags::QUIET),
            &sarif,
        );
    }
    crate::json_file::write(|style| {
        let sections = CombinedSections {
            check: check_result,
            duplication: duplication_result,
            health: health_result,
        };
        print_combined_json(combined_json_input(opts, sections, total_elapsed), style)
    });

    if print_machine_combined_report(
        opts,
        check_result,
        duplication_result,
        health_result,
        total_elapsed,
    )? {
        print_machine_baseline_notes(opts, check_result, duplication_result, health_result);
    } else {
        print_human_sections(
            opts,
            check_result,
            duplication_result,
            health_result,
            resolver,
        )?;
    }
    Ok(combined_gate_outcomes(
        check_result,
        duplication_result,
        health_result,
        CombinedGateFlags {
            fail_on_stale_baseline: opts.flags.contains(CombinedFlags::FAIL_ON_STALE_BASELINE),
        },
    ))
}

/// Record each baseline that `--fail-on-stale-baseline` cannot judge in this
/// run, before the first report renders.
fn record_unjudged_baselines(
    opts: &CombinedOptions<'_>,
    check_result: Option<&CheckResult>,
    duplication_result: Option<&DuplicationResult>,
    health_result: Option<&HealthResult>,
) {
    let enabled = opts.flags.contains(CombinedFlags::FAIL_ON_STALE_BASELINE);
    for loaded in [
        check_result.and_then(|result| result.baseline_staleness.as_ref()),
        duplication_result.and_then(|result| result.baseline_staleness.as_ref()),
    ] {
        crate::baseline_gate::record_unjudged(loaded, enabled);
    }
    if let Some(result) = health_result.filter(|_| opts.health_baseline.is_some()) {
        crate::baseline_gate::record_unjudged_health(result, enabled);
    }
}

/// Print the notes that only the duplication or health section states, for
/// example the `duplication.ignore` globs of a `--only-analyses duplication` run. The
/// dead-code section prints its own notes, so an entry that it also states
/// gets no second note.
fn print_section_ignore_list_notes(
    opts: &CombinedOptions<'_>,
    check_result: Option<&CheckResult>,
    duplication_result: Option<&DuplicationResult>,
    health_result: Option<&HealthResult>,
) {
    let quiet = opts.flags.contains(CombinedFlags::QUIET);
    if quiet || report::config_pattern_text::section_document_carries(opts.output) {
        return;
    }
    let duplication_diagnostics =
        duplication_result.map_or(&[][..], |result| result.workspace_diagnostics.as_slice());
    let health_diagnostics =
        health_result.map_or(&[][..], |result| result.workspace_diagnostics.as_slice());
    if duplication_diagnostics.is_empty() && health_diagnostics.is_empty() {
        return;
    }
    let stated = check_result.map_or(&[][..], |check| check.workspace_diagnostics.as_slice());
    let stated_keys: rustc_hash::FxHashSet<(&fallow_config::WorkspaceDiagnosticKind, &Path)> =
        stated
            .iter()
            .map(|own| (&own.kind, own.path.as_path()))
            .collect();
    let sections: Vec<fallow_config::WorkspaceDiagnostic> = duplication_diagnostics
        .iter()
        .chain(health_diagnostics)
        .filter(|diagnostic| !stated_keys.contains(&(&diagnostic.kind, diagnostic.path.as_path())))
        .cloned()
        .collect();
    report::config_pattern_text::print_section_stderr_notes(&sections, opts.output, quiet);
}

/// Human section printers already emit these baseline diagnostics.
fn print_machine_baseline_notes(
    opts: &CombinedOptions<'_>,
    check_result: Option<&CheckResult>,
    duplication_result: Option<&DuplicationResult>,
    health_result: Option<&HealthResult>,
) {
    crate::baseline_gate::gate_failed(
        check_result.and_then(|result| result.baseline_staleness.as_ref()),
        opts.flags.contains(CombinedFlags::FAIL_ON_STALE_BASELINE),
        fallow_engine::baseline::BaselineKind::DeadCode,
        opts.root,
    );
    crate::baseline_gate::gate_failed(
        duplication_result.and_then(|result| result.baseline_staleness.as_ref()),
        opts.flags.contains(CombinedFlags::FAIL_ON_STALE_BASELINE),
        fallow_engine::baseline::BaselineKind::Duplication,
        opts.root,
    );
    if let Some(result) = health_result {
        crate::baseline_gate::health_gate_failed(
            result,
            opts.health_baseline,
            opts.flags.contains(CombinedFlags::FAIL_ON_STALE_BASELINE),
        );
    }
}

fn print_machine_combined_report(
    opts: &CombinedOptions<'_>,
    check_result: Option<&CheckResult>,
    duplication_result: Option<&DuplicationResult>,
    health_result: Option<&HealthResult>,
    total_elapsed: std::time::Duration,
) -> Result<bool, ExitCode> {
    // A closure, so the config-file probe runs only for the formats that
    // serialize the envelope.
    let json_input = || {
        combined_json_input(
            opts,
            CombinedSections {
                check: check_result,
                duplication: duplication_result,
                health: health_result,
            },
            total_elapsed,
        )
    };
    if let Some(check) = check_result
        && combined_machine_format(opts.output)
    {
        report::config_pattern_text::print_stderr_notes(
            &check.workspace_diagnostics,
            opts.output,
            opts.flags.contains(CombinedFlags::QUIET),
        );
    }
    match opts.output {
        OutputFormat::Json => {
            let code = print_combined_json(json_input(), opts.json_style);
            combined_machine_success(code)
        }
        OutputFormat::Sarif => {
            let code = print_combined_sarif(check_result, duplication_result, health_result);
            combined_machine_success(code)
        }
        OutputFormat::CodeClimate => {
            let code = print_combined_codeclimate(check_result, duplication_result, health_result);
            combined_machine_success(code)
        }
        OutputFormat::PrCommentGithub | OutputFormat::PrCommentGitlab => print_combined_pr_comment(
            opts,
            json_input(),
            matches!(opts.output, OutputFormat::PrCommentGithub),
        ),
        OutputFormat::ReviewGithub | OutputFormat::ReviewGitlab => print_combined_review(
            opts,
            json_input(),
            matches!(opts.output, OutputFormat::ReviewGithub),
        ),
        OutputFormat::GithubAnnotations | OutputFormat::GithubSummary => {
            let code = print_combined_github_format(
                json_input(),
                matches!(opts.output, OutputFormat::GithubSummary),
            );
            combined_machine_success(code)
        }
        _ => Ok(false),
    }
}

/// Whether [`print_machine_combined_report`] renders `format` itself. The
/// other formats go through the dead-code printer, which prints its own
/// config pattern notes.
const fn combined_machine_format(format: OutputFormat) -> bool {
    matches!(
        format,
        OutputFormat::Json
            | OutputFormat::Sarif
            | OutputFormat::CodeClimate
            | OutputFormat::PrCommentGithub
            | OutputFormat::PrCommentGitlab
            | OutputFormat::ReviewGithub
            | OutputFormat::ReviewGitlab
            | OutputFormat::GithubAnnotations
            | OutputFormat::GithubSummary
    )
}

/// Render the combined run in a GitHub-native format from the same combined
/// JSON envelope `--format json` serializes.
fn print_combined_github_format(input: CombinedJsonPrintInput<'_>, summary: bool) -> ExitCode {
    let root = input.root;
    match build_combined_json_output(input) {
        Ok(envelope) => {
            if summary {
                report::github_summary::print_summary(
                    report::github_annotations::EnvelopeKind::Combined,
                    &envelope,
                    root,
                )
            } else {
                report::github_annotations::print_annotations(
                    report::github_annotations::EnvelopeKind::Combined,
                    &envelope,
                    root,
                )
            }
        }
        Err(code) => code,
    }
}

fn combined_machine_success(code: ExitCode) -> Result<bool, ExitCode> {
    if code != ExitCode::SUCCESS {
        return Err(code);
    }
    Ok(true)
}

fn combined_provider(github: bool) -> report::ci::pr_comment::Provider {
    if github {
        report::ci::pr_comment::Provider::Github
    } else {
        report::ci::pr_comment::Provider::Gitlab
    }
}

/// The status note of the combined comment, read from the envelope that
/// `--format json` prints for this run.
///
/// The saved render reads the note from the same envelope through the same
/// function, so `fallow report --from` and the live comment state the same
/// clauses in the same order.
fn combined_status_note(
    input: CombinedJsonPrintInput<'_>,
    output: OutputFormat,
) -> Result<Option<String>, ExitCode> {
    let envelope = build_combined_json_output(input)?;
    crate::cli_report::envelope_status_note(
        report::github_annotations::EnvelopeKind::Combined,
        &envelope,
        None,
    )
    .map_err(|error| {
        crate::emit_known_failure(
            &error,
            INVALID_INPUT,
            output,
            crate::telemetry::FailureReason::Validation,
        )
    })
}

fn print_combined_pr_comment(
    opts: &CombinedOptions<'_>,
    input: CombinedJsonPrintInput<'_>,
    github: bool,
) -> Result<bool, ExitCode> {
    let envelope = build_combined_json_output(input)?;
    combined_machine_success(crate::cli_report::render_live_combined_pr_comment(
        combined_provider(github),
        &envelope,
        opts.root,
        crate::runtime_support::ConfigFlags {
            path: opts.config_path.as_deref(),
            allow_remote_extends: opts.flags.contains(CombinedFlags::ALLOW_REMOTE_EXTENDS),
            code_config: None,
        },
        opts.output,
    ))
}

fn count_label(count: usize, singular: &str, plural: &str) -> String {
    let noun = if count == 1 { singular } else { plural };
    format!("{count} {noun}")
}

/// Render the combined review envelope. Its summary body carries the status
/// note and the unmatched config patterns, as the combined sticky comment and
/// `fallow report --from` on the saved envelope do.
fn print_combined_review(
    opts: &CombinedOptions<'_>,
    input: CombinedJsonPrintInput<'_>,
    github: bool,
) -> Result<bool, ExitCode> {
    let CombinedJsonPrintInput {
        check_result,
        duplication_result,
        health_result,
        gate_flags,
        ..
    } = input;
    let gates = combined_gate_outcomes(check_result, duplication_result, health_result, gate_flags);
    let status_note = combined_status_note(input, opts.output)?;
    let issues =
        build_combined_codeclimate_findings(check_result, duplication_result, health_result);
    let code = report::ci::review::print_review_envelope_from_codeclimate_findings(
        "combined",
        combined_provider(github),
        &issues,
        report::ci::review::ReviewSummaryNotes {
            message: status_note.as_deref(),
            config_patterns: check_result
                .map_or(&[], |check| check.workspace_diagnostics.as_slice()),
            audit_gate: None,
            gates: &report::gate_outcome_text::gate_rows_for_gates(gates.as_ref()),
            exit_code: fallow_engine::programmatic::gates::exit_code(gates.as_ref()),
        },
    );
    combined_machine_success(code)
}

/// Print human/compact/markdown sections with optional section headers.
fn print_human_sections(
    opts: &CombinedOptions<'_>,
    check_result: Option<&CheckResult>,
    duplication_result: Option<&DuplicationResult>,
    health_result: Option<&HealthResult>,
    resolver: Option<report::OwnershipResolver>,
) -> Result<(), ExitCode> {
    let show_headers =
        matches!(opts.output, OutputFormat::Human) && !opts.flags.contains(CombinedFlags::QUIET);

    if show_headers {
        if let Some(result) = health_result {
            print_orientation_header(result, check_result, opts.root);
        } else if let Some(result) = check_result {
            print_entry_point_summary(&result.results);
        }
    }

    // The stage's own list, never the run registry: a combined run walks
    // once per analysis and a registry read answers "whichever walk wrote
    // last" (issue #2366).
    if let Some(result) = check_result {
        crate::discovery_note::print_all_source_excluded_warning(
            &result.workspace_diagnostics,
            result.discovered_file_count,
            result.flags.contains(CheckResultFlags::EXPLAIN_SKIPPED),
            opts.flags.contains(CombinedFlags::QUIET),
            opts.output,
        );
        crate::discovery_note::print_default_ignore_exclusion_note(
            opts.root,
            &result.workspace_diagnostics,
            result.flags.contains(CheckResultFlags::EXPLAIN_SKIPPED),
            opts.flags.contains(CombinedFlags::QUIET),
            opts.output,
        );
    }

    let has_any_findings = check_result.is_some_and(|result| result.results.total_findings() > 0)
        || duplication_result.is_some_and(|result| !result.report.clone_groups.is_empty())
        || health_result.is_some_and(|result| !result.report.findings.is_empty());
    print_combined_hints(
        opts,
        check_result,
        duplication_result,
        health_result,
        show_headers,
        has_any_findings,
    );

    let failed_parse_files =
        combined_parse_error_outcome(check_result, duplication_result, health_result)
            .map_or(0, |outcome| outcome.files.len());
    // A section can return its standalone gate verdict. The combined
    // envelope owns those gates, so propagate only errors from the printer.
    for code in [
        print_check_section(opts, check_result, resolver, show_headers),
        print_duplication_section(opts, duplication_result, failed_parse_files, show_headers),
        print_health_section(opts, health_result, show_headers),
    ] {
        if code != ExitCode::SUCCESS && code != crate::exit_codes::exit_gate_failed() {
            return Err(code);
        }
    }
    Ok(())
}

fn print_combined_hints(
    opts: &CombinedOptions<'_>,
    check_result: Option<&CheckResult>,
    duplication_result: Option<&DuplicationResult>,
    health_result: Option<&HealthResult>,
    show_headers: bool,
    has_any_findings: bool,
) {
    if !show_headers
        || !has_any_findings
        || !std::io::stdout().is_terminal()
        || crate::report::sink::is_redirected()
    {
        return;
    }

    outln!(
        "{}",
        "Tip: run `fallow explain <rule-code>`, for example `fallow explain unused-file`.".dimmed()
    );
    outln!();

    let duplication_payload = duplication_result
        .map(|result| DuplicationReportPayload::<EngineCloneMetadata>::from_report(&result.report));
    if let Some(step) = crate::report::suggestions::top_combined_next_step(
        check_result.map(|result| &result.results),
        duplication_payload.as_ref(),
        health_result.map(|result| &result.report),
        opts.root,
    ) {
        outln!(
            "{}",
            format!("Next: {}  ({})", step.command, step.reason).dimmed()
        );
        outln!();
    }
}

fn print_check_section(
    opts: &CombinedOptions<'_>,
    check_result: Option<&CheckResult>,
    resolver: Option<report::OwnershipResolver>,
    show_headers: bool,
) -> ExitCode {
    let Some(result) = check_result else {
        return ExitCode::SUCCESS;
    };
    // `--only-analyses architecture` reports no dead-code finding type, so the section
    // has no "Dead Code" heading and starts at the "Architecture" category.
    let only_architecture = opts.architecture == crate::check::ArchitectureSelection::Only;
    if show_headers && !only_architecture {
        errln!();
        errln!("── Dead Code ──────────────────────────────────────");
    }
    crate::check::print_check_result(
        result,
        crate::check::PrintCheckOptions {
            flags: fallow_types::flag_set!(PrintCheckFlags {
                QUIET: opts.flags.contains(CombinedFlags::QUIET),
                EXPLAIN: opts.flags.contains(CombinedFlags::EXPLAIN),
                SUMMARY: opts.flags.contains(CombinedFlags::SUMMARY),
                SUMMARY_HEADING: !show_headers,
            }),
            group_by: resolver,
            top: None,
            type_aware_scope: Some("dead-code"),
            json_style: crate::json_style::JsonStyle::Compact,
            // The same "Architecture" category with and without `--quiet`.
            architecture_layout: if only_architecture {
                report::ArchitectureLayout::Only
            } else {
                report::ArchitectureLayout::Split
            },
        },
    )
}

fn print_duplication_section(
    opts: &CombinedOptions<'_>,
    duplication_result: Option<&DuplicationResult>,
    failed_parse_files: usize,
    show_headers: bool,
) -> ExitCode {
    let Some(result) = duplication_result else {
        return ExitCode::SUCCESS;
    };
    if show_headers {
        errln!();
        errln!("── Duplication ────────────────────────────────────");
    }
    crate::duplication::print_duplication_result(&crate::duplication::DuplicationRenderOptions {
        result,
        flags: fallow_types::flag_set!(DuplicationRenderFlags {
            QUIET: opts.flags.contains(CombinedFlags::QUIET),
            EXPLAIN: opts.flags.contains(CombinedFlags::EXPLAIN),
            SUMMARY: opts.flags.contains(CombinedFlags::SUMMARY),
            SUMMARY_HEADING: !show_headers,
        }),
        run_failed_parse_files: failed_parse_files,
        json_style: opts.json_style,
    })
}

fn print_health_section(
    opts: &CombinedOptions<'_>,
    health_result: Option<&HealthResult>,
    show_headers: bool,
) -> ExitCode {
    let Some(result) = health_result else {
        return ExitCode::SUCCESS;
    };
    if show_headers {
        errln!();
        errln!("── Complexity ─────────────────────────────────────");
    }
    if let Some(ref timings) = result.timings {
        report::print_health_performance(timings, opts.output, opts.json_style);
    }
    crate::health::print_health_result(
        result,
        crate::health::HealthPrintOptions {
            flags: fallow_types::flag_set!(HealthPrintFlags {
                QUIET: opts.flags.contains(CombinedFlags::QUIET),
                EXPLAIN: opts.flags.contains(CombinedFlags::EXPLAIN),
                SUMMARY: opts.flags.contains(CombinedFlags::SUMMARY),
                SUMMARY_HEADING: !show_headers,
                SKIP_SCORE_AND_TREND: true,
            }),
            gates: fallow_engine::health::HealthGateOptions {
                flags: HealthGateFlags::empty()
                    .with_value(HealthGateFlags::REPORT_ONLY, crate::gates::report_only())
                    .with_value(
                        HealthGateFlags::FAIL_ON_STALE_BASELINE,
                        opts.flags.contains(CombinedFlags::FAIL_ON_STALE_BASELINE),
                    ),
                // The analysis already promoted `warn` findings, so the print
                // has no use for the flag.
                ..fallow_engine::health::HealthGateOptions::default()
            },
            baseline_path: opts.health_baseline,
            type_aware_scope: Some("health"),
            json_style: opts.json_style,
        },
    )
}

/// Print one exit reason for all failed sections.
pub(super) fn print_combined_exit_reason(
    opts: &CombinedOptions<'_>,
    check_result: Option<&CheckResult>,
    gates: &fallow_output::GateOutcomes,
) {
    let machine = combined_machine_format(opts.output);
    let own_lines = combined_own_lines(
        machine,
        opts.flags.contains(CombinedFlags::QUIET),
        check_result,
    );
    crate::gates::print_exit_reason(&crate::gates::ExitReason {
        gates: Some(gates),
        code: fallow_output::exit_code::EXIT_GATE_FAILED,
        fail_on_findings: opts.flags.contains(CombinedFlags::FAIL_ON_FINDINGS),
        quiet: opts.flags.contains(CombinedFlags::QUIET),
        output: opts.output,
        own_lines: &own_lines,
    });
}

/// The gates of a bare run that already printed their own failure line.
///
/// The regression outcome prints when the run is not quiet. On the human path,
/// the duplication section prints the threshold line in every mode, and the
/// dead-code section prints the type-aware completeness line when the run is
/// not quiet.
fn combined_own_lines(
    machine: bool,
    quiet: bool,
    check_result: Option<&CheckResult>,
) -> Vec<fallow_output::GateName> {
    use fallow_output::GateName;
    let mut own = Vec::new();
    if !quiet {
        own.push(GateName::Regression);
    }
    if !machine {
        own.push(GateName::DuplicationThreshold);
        if !quiet && check_result.is_some_and(crate::check::type_aware_completeness_incomplete) {
            own.push(GateName::TypeAwareRequire);
        }
    }
    own
}

/// Handle regression outcome and print failure summary.
pub(super) fn handle_regression_and_summary(
    failed: bool,
    opts: &CombinedOptions<'_>,
    check_result: Option<&CheckResult>,
    duplication_result: Option<&DuplicationResult>,
    health_result: Option<&HealthResult>,
) {
    let quiet = opts.flags.contains(CombinedFlags::QUIET);
    // The human dead-code section prints the regression verdict itself.
    if !quiet
        && combined_machine_format(opts.output)
        && let Some(outcome) = check_result.and_then(|result| result.regression.as_ref())
    {
        regression::print_regression_outcome(outcome);
    }

    if failed && !quiet {
        let failed = failed_analyses(opts, check_result, duplication_result, health_result);
        print_failure_summary(
            opts.root,
            failed,
            check_result,
            duplication_result,
            health_result,
        );
    }
}

/// The analyses of a bare run with a gate that fails the run.
///
/// A section with findings does not always fail the run: clone groups fail it
/// at error severity or above the duplication threshold, and a
/// health baseline can accept every complexity finding. The `Failed:` line
/// names only the analyses that this function marks.
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
struct FailedAnalyses {
    dead_code: bool,
    duplication: bool,
    health: bool,
}

fn failed_analyses(
    opts: &CombinedOptions<'_>,
    check_result: Option<&CheckResult>,
    duplication_result: Option<&DuplicationResult>,
    health_result: Option<&HealthResult>,
) -> FailedAnalyses {
    let gates = combined_gate_outcomes(
        check_result,
        duplication_result,
        health_result,
        CombinedGateFlags {
            fail_on_stale_baseline: opts.flags.contains(CombinedFlags::FAIL_ON_STALE_BASELINE),
        },
    );
    gates
        .as_ref()
        .map_or_else(FailedAnalyses::default, failed_analyses_from_gates)
}

fn failed_analyses_from_gates(gates: &fallow_output::GateOutcomes) -> FailedAnalyses {
    use fallow_output::GateName;
    let fails = |names: &[GateName]| {
        names.iter().any(|name| {
            gates
                .get(name)
                .is_some_and(fallow_output::GateOutcome::fails_run)
        })
    };
    FailedAnalyses {
        dead_code: fails(&[GateName::ErrorSeverityFindings, GateName::Regression]),
        duplication: fails(&[
            GateName::DuplicationThreshold,
            GateName::DuplicationFindings,
        ]),
        health: fails(&[GateName::HealthFindings, GateName::HealthCoverageGaps]),
    }
}

/// Print a summary line listing which analyses had failures.
fn print_failure_summary(
    root: &Path,
    failed: FailedAnalyses,
    check_result: Option<&CheckResult>,
    duplication_result: Option<&DuplicationResult>,
    health_result: Option<&HealthResult>,
) {
    let parts = failure_summary_parts(failed, check_result, duplication_result, health_result);
    if parts.is_empty() {
        return;
    }

    let nudge = if failed.health {
        health_failure_nudge(root, health_result)
    } else {
        String::new()
    };
    errln!("\nFailed: {}{nudge}", parts.join(", "));
    print_failure_followups(root);
}

fn failure_summary_parts(
    failed: FailedAnalyses,
    check_result: Option<&CheckResult>,
    duplication_result: Option<&DuplicationResult>,
    health_result: Option<&HealthResult>,
) -> Vec<String> {
    let mut parts = Vec::new();
    if failed.dead_code
        && let Some(r) = check_result
    {
        let all = r.results.total_findings();
        let architecture = report::architecture_finding_count(&r.results);
        let dead = all - architecture;
        let delta = r.baseline_deltas.as_ref().map(|d| d.total_delta);
        for (section, issues) in [("dead-code", dead), ("architecture", architecture)] {
            if issues > 0 {
                // A shared baseline delta describes a section only when it owns all findings.
                parts.push(check_failure_label(
                    section,
                    issues,
                    delta.filter(|_| issues == all),
                ));
            }
        }
    }
    if let Some(r) = duplication_result {
        // A stale marker at `error` fails the shared error-severity gate.
        let stale = if failed.dead_code {
            crate::gates::error_severity_count(&r.report.stale_suppressions)
        } else {
            0
        };
        let groups = failed.duplication.then_some(r.report.clone_groups.len());
        let invalid = if failed.dead_code {
            r.report.marker_errors() - stale
        } else {
            0
        };
        if groups.is_some() || stale + invalid > 0 {
            parts.push(duplication_failure_label(groups, stale, invalid));
        }
    }
    if failed.health
        && let Some(r) = health_result
    {
        // The findings after the baseline, the same count the gate reads.
        let blocking = fallow_engine::programmatic::gates::health::blocking_findings_count(r);
        parts.push(if r.findings_gate.invalid_threshold_overrides > 0 {
            check_failure_label("health", blocking, None)
        } else {
            health_failure_label(blocking)
        });
    }
    parts
}

/// `health (<n> above threshold)` for the `Failed:` line, or `health` when
/// only the coverage-gap gate failed.
fn health_failure_label(blocking: usize) -> String {
    if blocking == 0 {
        "health".to_string()
    } else {
        format!("health ({blocking} above threshold)")
    }
}

/// `<section> (<n> finding[s][, <delta> since baseline])` for the `Failed:` line.
fn check_failure_label(section: &str, issues: usize, total_delta: Option<i64>) -> String {
    let delta_suffix = total_delta.map_or_else(String::new, |delta| match delta.cmp(&0) {
        std::cmp::Ordering::Greater => format!(", +{delta} since baseline"),
        std::cmp::Ordering::Less => format!(", {delta} since baseline"),
        std::cmp::Ordering::Equal => ", \u{00b1}0 since baseline".to_string(),
    });
    format!(
        "{section} ({}{delta_suffix})",
        count_label(issues, "finding", "findings")
    )
}

/// `duplication (<n> clone group[s])` for the `Failed:` line.
fn duplication_failure_label(groups: Option<usize>, stale: usize, invalid: usize) -> String {
    let mut counts = Vec::new();
    if let Some(groups) = groups {
        counts.push(count_label(groups, "clone group", "clone groups"));
    }
    if stale > 0 {
        counts.push(count_label(
            stale,
            "stale suppression",
            "stale suppressions",
        ));
    }
    if invalid > 0 {
        counts.push(count_label(
            invalid,
            "invalid suppression marker",
            "invalid suppression markers",
        ));
    }
    format!("duplication ({})", counts.join(", "))
}

fn health_failure_nudge(root: &Path, health_result: Option<&HealthResult>) -> String {
    health_result
        .filter(|r| !r.report.targets.is_empty())
        .map_or_default(|r| {
            if let Some(top) = r
                .report
                .targets
                .iter()
                .find(|t| !is_non_production_path(&t.path, root))
            {
                let name = report::format_display_path(&top.path, root);
                format!(": start with {name}")
            } else {
                String::new()
            }
        })
}

fn print_failure_followups(root: &Path) {
    // Periodic value digest: prose counterpart of the `impact-report`
    // next-step, at most weekly (the cadence stamp lives in the impact
    // store) and only with non-zero numbers. Shares the caller's quiet
    // gate; CI and disabled suggestions suppress it inside the peek.
    if let Some(digest) = crate::report::suggestions::due_impact_digest(root) {
        errln!(
            "{}",
            crate::report::suggestions::impact_digest_line(digest).dimmed()
        );
    }

    // First-contact setup hint: prose counterpart of the `setup`
    // next-step, printed after the failure summary so it is the last
    // thing a human reads on a big first run instead of scrolling away
    // with the header. Deliberately not TTY-gated (agents reading piped
    // human output are a primary audience); quiet is gated by the caller,
    // and CI, configured projects, suggestions off, and a recorded
    // decline (`fallow init --decline`) suppress it here.
    if crate::report::suggestions::suggestions_enabled()
        && crate::report::suggestions::setup_pointer_applicable(root)
    {
        errln!("{}", crate::report::suggestions::setup_hint().dimmed());
    }
}

/// Print combined JSON output wrapping check, duplication, and health results.
#[derive(Clone, Copy)]
struct CombinedJsonPrintInput<'a> {
    run: &'a fallow_engine::resolved_run::ResolvedRun,
    architecture: crate::check::ArchitectureSelection,
    check_result: Option<&'a CheckResult>,
    duplication_result: Option<&'a DuplicationResult>,
    health_result: Option<&'a HealthResult>,
    root: &'a std::path::Path,
    elapsed: std::time::Duration,
    explain: bool,
    grouped_by: Option<fallow_output::GroupByMode>,
    config_fixable: bool,
    gate_flags: CombinedGateFlags,
}

/// The analysis results of a bare run. `None` for an analysis that did not
/// run.
#[derive(Clone, Copy)]
struct CombinedSections<'a> {
    check: Option<&'a CheckResult>,
    duplication: Option<&'a DuplicationResult>,
    health: Option<&'a HealthResult>,
}

fn combined_json_input<'a>(
    opts: &CombinedOptions<'a>,
    sections: CombinedSections<'a>,
    elapsed: std::time::Duration,
) -> CombinedJsonPrintInput<'a> {
    CombinedJsonPrintInput {
        run: opts.run,
        architecture: opts.architecture,
        check_result: sections.check,
        duplication_result: sections.duplication,
        health_result: sections.health,
        root: opts.root,
        elapsed,
        explain: opts.flags.contains(CombinedFlags::EXPLAIN),
        grouped_by: opts.group_by.map(Into::into),
        config_fixable: crate::fix::is_config_fixable(opts.root, opts.config_path.as_ref()),
        gate_flags: CombinedGateFlags {
            fail_on_stale_baseline: opts.flags.contains(CombinedFlags::FAIL_ON_STALE_BASELINE),
        },
    }
}

/// The flags of a bare `fallow` run that arm or enforce a gate in
/// `gate_outcomes`.
#[derive(Clone, Copy)]
struct CombinedGateFlags {
    /// `--fail-on-stale-baseline`.
    fail_on_stale_baseline: bool,
}

fn print_combined_json(
    input: CombinedJsonPrintInput<'_>,
    json_style: crate::json_style::JsonStyle,
) -> ExitCode {
    if matches!(
        json_style,
        crate::json_style::JsonStyle::Compact | crate::json_style::JsonStyle::Pretty
    ) {
        let pretty = matches!(json_style, crate::json_style::JsonStyle::Pretty);
        let duplication_fingerprints = input.duplication_result.map(|result| {
            <EngineCloneMetadata as fallow_output::duplication_output::CloneMetadata>::fingerprints(
                &result.report.clone_groups,
            )
        });
        let fp_refs: Vec<&str> = duplication_fingerprints
            .as_ref()
            .map_or_default(|(_, ordered)| ordered.iter().map(String::as_str).collect());
        let next_steps = crate::report::suggestions::build_combined_next_steps_with_fingerprints(
            input.check_result.map(|result| &result.results),
            &fp_refs,
            input.health_result.map(|result| &result.report),
            input.root,
            crate::report::suggestions::setup_pointer_applicable(input.root),
            crate::report::suggestions::due_impact_digest(input.root),
        );
        let workspace_diagnostics = combined_workspace_diagnostics(&input);
        let duplication_baseline = input
            .duplication_result
            .and_then(|result| result.baseline_staleness.as_ref())
            .map(|loaded| loaded.to_envelope(0));
        let run_id = crate::output_runtime::telemetry_analysis_run_id();
        let output_input = CombinedJsonOutputInput::<EngineCloneMetadata> {
            grouped_by: input.grouped_by,
            package_baselines: fallow_engine::change_scope::first_package_baselines([
                input
                    .check_result
                    .map(|run| run.package_baselines.as_slice()),
                input
                    .duplication_result
                    .map(|run| run.package_baselines.as_slice()),
            ]),
            gate_outcomes: combined_gate_outcomes(
                input.check_result,
                input.duplication_result,
                input.health_result,
                input.gate_flags,
            ),
            request_outcomes: crate::requests::request_outcomes(),
            check: input.check_result.map(|result| CombinedCheckJsonSection {
                results: &result.results,
                root: &result.config.root,
                elapsed: result.elapsed,
                config_fixable: input.config_fixable,
                extras: check_json_extras_for_combined(result),
            }),
            duplication: None,
            health: input.health_result.map(|result| &result.report),
            health_grouping: input
                .health_result
                .and_then(|result| result.grouping.as_ref()),
            root: input.root,
            elapsed: input.elapsed,
            explain: input.explain,
            type_aware: combined_check_type_aware_meta(input.check_result, input.health_result),
            health_type_aware: input
                .health_result
                .and_then(|result| result.type_aware_meta.clone()),
            workspace_diagnostics,
            next_steps,
            telemetry_analysis_run_id: run_id.as_deref(),
            skipped: fallow_engine::programmatic::runtime::skipped_analyses(
                input.run,
                input.architecture,
            ),
        };
        let duplication_report = input
            .duplication_result
            .map(|result| result.report.as_ref());
        return match crate::report::sink::write_streamed_line(|writer| {
            fallow_output::combined_output::write_combined_json_with_fingerprints(
                writer,
                output_input,
                duplication_report,
                duplication_baseline.as_ref(),
                duplication_fingerprints.as_ref(),
                pretty,
            )
        }) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => emit_input_error(
                &format!("JSON serialization error: {e}"),
                OutputFormat::Json,
            ),
        };
    }

    let output = match build_combined_json_output(input) {
        Ok(output) => output,
        Err(code) => return code,
    };
    emit_combined_json_output(output, json_style)
}

/// Union of what each analysis in the combined run recorded, deduplicated on
/// kind plus path.
///
/// A combined run walks the project once per analysis, each walk replaces the
/// previous walk's source-discovery entries in the shared diagnostics registry,
/// and a per-analysis `production` mode gives those walks different file sets.
/// Reading the registry once at output time therefore reports only what the
/// last walk wrote, which can be narrower than the standalone `dead-code`
/// envelope of the same project and, when two walks run concurrently, differs
/// between runs of the same command. Every section instead carries the list its
/// own analysis observed, captured from that walk's return value, so the union
/// is the same on every run and cannot import process-global history.
///
/// The union has `no-source-files-analyzed` only when each analysis has it. A
/// duplication run that takes the files of the dead-code analysis does not
/// count, because its own list has no entry for a file walk.
fn combined_workspace_diagnostics(
    input: &CombinedJsonPrintInput<'_>,
) -> Vec<fallow_config::WorkspaceDiagnostic> {
    let slices: [&[fallow_config::WorkspaceDiagnostic]; 3] = [
        input
            .check_result
            .map_or(&[][..], |result| result.workspace_diagnostics.as_slice()),
        input
            .health_result
            .map_or(&[][..], |result| result.workspace_diagnostics.as_slice()),
        input
            .duplication_result
            .map_or(&[][..], |result| result.workspace_diagnostics.as_slice()),
    ];
    let [dead_code, health, duplication] = slices;
    let walked = [
        input.check_result.map(|_| dead_code),
        input.health_result.map(|_| health),
        input
            .duplication_result
            .filter(|result| !result.flags.contains(DuplicationResultFlags::REUSES_FILES))
            .map(|_| duplication),
    ];
    let mut merged = fallow_types::workspace::merge_workspace_diagnostic_slices(&slices);
    merged.retain(fallow_types::workspace::whole_run_diagnostics(
        walked.into_iter().flatten(),
    ));
    merged
}

fn build_combined_json_output(
    input: CombinedJsonPrintInput<'_>,
) -> Result<serde_json::Value, ExitCode> {
    let duplication_payload = input
        .duplication_result
        .map(|result| DuplicationReportPayload::<EngineCloneMetadata>::from_report(&result.report));
    let next_steps = combined_next_steps(
        input.check_result,
        duplication_payload.as_ref(),
        input.health_result,
        input.root,
    );
    let workspace_diagnostics = combined_workspace_diagnostics(&input);

    fallow_output::combined_output::combined_render_model(CombinedJsonOutputInput {
        grouped_by: input.grouped_by,
        package_baselines: fallow_engine::change_scope::first_package_baselines([
            input
                .check_result
                .map(|run| run.package_baselines.as_slice()),
            input
                .duplication_result
                .map(|run| run.package_baselines.as_slice()),
        ]),
        gate_outcomes: combined_gate_outcomes(
            input.check_result,
            input.duplication_result,
            input.health_result,
            input.gate_flags,
        ),
        request_outcomes: crate::requests::request_outcomes(),
        check: input.check_result.map(|result| CombinedCheckJsonSection {
            results: &result.results,
            root: &result.config.root,
            elapsed: result.elapsed,
            config_fixable: input.config_fixable,
            extras: check_json_extras_for_combined(result),
        }),
        duplication: duplication_payload.as_ref(),
        health: input.health_result.map(|result| &result.report),
        health_grouping: input
            .health_result
            .and_then(|result| result.grouping.as_ref()),
        root: input.root,
        elapsed: input.elapsed,
        explain: input.explain,
        type_aware: combined_check_type_aware_meta(input.check_result, input.health_result),
        health_type_aware: input
            .health_result
            .and_then(|result| result.type_aware_meta.clone()),
        workspace_diagnostics,
        next_steps,
        telemetry_analysis_run_id: crate::output_runtime::telemetry_analysis_run_id().as_deref(),
        skipped: fallow_engine::programmatic::runtime::skipped_analyses(
            input.run,
            input.architecture,
        ),
    })
    .and_then(|mut envelope| {
        if let Some(section) = envelope.get_mut("duplication") {
            let baseline = input
                .duplication_result
                .and_then(|result| result.baseline_staleness.as_ref())
                .map(|loaded| loaded.to_envelope(0));
            fallow_output::wire::insert_baseline_staleness(section, baseline.as_ref())?;
        }
        Ok(envelope)
    })
    .map_err(|err| json_output_error(&err))
}

fn combined_next_steps(
    check: Option<&CheckResult>,
    duplication_payload: Option<&DuplicationReportPayload<EngineCloneMetadata>>,
    health: Option<&HealthResult>,
    root: &std::path::Path,
) -> Vec<fallow_types::output::NextStep> {
    crate::report::suggestions::build_combined_next_steps(
        check.map(|result| &result.results),
        duplication_payload,
        health.map(|result| &result.report),
        root,
        crate::report::suggestions::setup_pointer_applicable(root),
        crate::report::suggestions::due_impact_digest(root),
    )
}

fn emit_combined_json_output(
    output: serde_json::Value,
    json_style: crate::json_style::JsonStyle,
) -> ExitCode {
    match json_style.serialize_report(output) {
        Ok(json) => {
            outln!("{json}");
            ExitCode::SUCCESS
        }
        Err(e) => emit_input_error(
            &format!("JSON serialization error: {e}"),
            OutputFormat::Json,
        ),
    }
}

/// The combined run's type-aware completeness rule, shared by the exit path and
/// the `gate_outcomes` entry.
///
/// The gate fails when one of these rules fails:
///
/// - The combined rule. It keys on the resolved config and on
///   `identity.completeness`. The meta is selected `check` first and `health`
///   second.
/// - The rule of the dead-code section print,
///   [`crate::check::type_aware_completeness_incomplete`].
/// - The rule of the health section print,
///   [`crate::health::type_aware_completeness_incomplete`].
///
/// The human path prints each section, and each section print applies its own
/// rule to the exit code. The gate reads the same rules, so a section that
/// exits 1 on type-aware completeness always gives a failed gate entry, and
/// the exit-reason line names the gate.
pub fn combined_type_aware_gate_failed(
    check_result: Option<&CheckResult>,
    health_result: Option<&crate::health::HealthResult>,
) -> bool {
    combined_identity_incomplete(check_result, health_result)
        || check_result.is_some_and(crate::check::type_aware_completeness_incomplete)
        || health_result.is_some_and(crate::health::type_aware_completeness_incomplete)
}

/// Build `_meta.check.type_aware` for combined JSON and SARIF output without
/// mutating `check.type_aware_meta`, so dead-code baselines keep their own
/// semantic identity.
///
/// When `TypeCoupling` piggybacked on the dead-code batch, queries and timings
/// are already present on `check.type_aware_meta`, so only `health_meta.identity`
/// is merged into the run-level identity. When health ran a separate coupling
/// batch, the full `health_meta` is merged.
fn combined_check_type_aware_meta(
    check_result: Option<&CheckResult>,
    health_result: Option<&HealthResult>,
) -> Option<fallow_types::envelope::TypeAwareMeta> {
    let check = check_result?;
    let mut meta = check.type_aware_meta.clone();
    if let Some(health_meta) = health_result.and_then(|result| result.type_aware_meta.as_ref()) {
        match meta.as_mut() {
            Some(base) if base.type_coupling.is_none() => {
                fallow_type_aware::merge_type_aware_meta(base, health_meta.clone());
            }
            Some(base) => {
                fallow_type_aware::merge_semantic_identity(
                    &mut base.identity,
                    health_meta.identity.clone(),
                );
            }
            None => meta = Some(health_meta.clone()),
        }
    }
    meta
}

fn combined_identity_incomplete(
    check_result: Option<&CheckResult>,
    health_result: Option<&crate::health::HealthResult>,
) -> bool {
    combined_type_aware_requested(check_result, health_result)
        && [
            check_result.and_then(|result| result.type_aware_meta.as_ref()),
            health_result.and_then(|result| result.type_aware_meta.as_ref()),
        ]
        .into_iter()
        .flatten()
        .any(|meta| {
            meta.identity.as_ref().is_some_and(|identity| {
                identity.completeness != fallow_types::semantic::SemanticCompleteness::Complete
            })
        })
}

/// The combined run's verdicts, merged into one root-level object.
///
/// Root rather than per-section, matching where the combined envelope already
/// carries `workspace_diagnostics`, so a consumer reads one place instead of
/// three and the `.check.regression` versus `.regression` split stops mattering
/// for the verdict.
///
/// Each section supplies its default gate. Dead code uses
/// `error-severity-findings`, duplication uses `duplication-findings`,
/// and health uses `health-findings`.
///
/// Combined mode accepts none of the health gate flags (`--min-score`,
/// `--min-severity`, `--threshold`), so the health sub-analysis arms only its
/// default rule and, when the coverage rule is `error`, the coverage-gap
/// gate.
fn combined_gate_outcomes(
    check_result: Option<&CheckResult>,
    duplication_result: Option<&DuplicationResult>,
    health_result: Option<&HealthResult>,
    flags: CombinedGateFlags,
) -> Option<fallow_output::GateOutcomes> {
    crate::gates::combined_gate_outcomes(&crate::gates::CombinedGateInputs {
        regression: check_result.and_then(|result| result.regression.as_ref()),
        baselines: [
            check_result
                .and_then(|result| result.baseline_staleness.as_ref())
                .map(|loaded| loaded.to_envelope(0)),
            duplication_result
                .and_then(|result| result.baseline_staleness.as_ref())
                .map(|loaded| loaded.to_envelope(0)),
            health_result.and_then(|result| result.report.summary.baseline_staleness),
        ],
        fail_on_stale_baseline: flags.fail_on_stale_baseline,
        type_aware_failed: combined_type_aware_gate_outcome(check_result, health_result),
        type_aware_metas: check_result
            .and_then(|result| result.type_aware_meta.as_ref())
            .into_iter()
            .chain(health_result.and_then(|result| result.type_aware_meta.as_ref()))
            .collect(),
        type_aware_sidecar_missing: check_result.is_some_and(|result| {
            result
                .config
                .runtime
                .contains(fallow_config::ResolvedConfigFlags::SEMANTIC_REFINABLE_CAPPED)
        }),
        duplication: duplication_result.map(|result| result.clones),
        error_findings: combined_error_findings(check_result, duplication_result),
        health_blocking_findings: health_result
            .map(|r| fallow_engine::programmatic::gates::health::blocking_findings_count(r)),
        health_coverage_gaps: health_result.and_then(|result| {
            result
                .should_fail_on_coverage_gaps
                .then_some(result.coverage_gaps_has_error_findings)
        }),
        parse_error: combined_parse_error_outcome(check_result, duplication_result, health_result),
    })
}

/// The findings at `error` severity: the dead-code findings plus the suppression
/// markers of the duplication section. `None` when neither
/// section can hold one.
fn combined_error_findings(
    check_result: Option<&CheckResult>,
    duplication_result: Option<&DuplicationResult>,
) -> Option<usize> {
    let check = check_result.map(|result| {
        crate::check::rules::count_error_severity_findings(
            &result.results,
            &crate::check::effective_check_rules(result),
            Some(&result.config),
            result.flags.contains(CheckResultFlags::FAIL_ON_FINDINGS),
        )
    });
    let stale_markers = duplication_result
        .map(|result| &result.report)
        .filter(|r| !r.stale_suppressions.is_empty() || !r.range_marker_problems.is_empty())
        .map(|report| report.marker_errors());
    match (check, stale_markers) {
        (None, None) => None,
        (check, stale) => Some(check.unwrap_or(0) + stale.unwrap_or(0)),
    }
}

/// The combined run's `parse-error` gate over its dead-code, duplication and
/// health sections, shared by the exit path and the `gate_outcomes` entry. `None`
/// unless the flag or the config key armed it. The combined run applies this
/// gate in every output format, so the entry keeps `enforced: true`.
fn combined_parse_error_outcome(
    check_result: Option<&CheckResult>,
    duplication_result: Option<&DuplicationResult>,
    health_result: Option<&crate::health::HealthResult>,
) -> Option<fallow_output::GateOutcome> {
    let sections: Vec<_> = check_result
        .map(|result| (&result.config, result.workspace_diagnostics.as_slice()))
        .into_iter()
        .chain(
            duplication_result
                .map(|result| (&result.config, result.workspace_diagnostics.as_slice())),
        )
        .chain(
            health_result.map(|result| (&result.config, result.workspace_diagnostics.as_slice())),
        )
        .collect();
    crate::gates::sections_parse_error_outcome(&sections)
}

/// The verdict of the type-aware completeness gate, `None` when the run did
/// not arm the gate. A section print that fails the gate also arms it, so the
/// run never exits 1 on a gate it does not publish.
fn combined_type_aware_gate_outcome(
    check_result: Option<&CheckResult>,
    health_result: Option<&HealthResult>,
) -> Option<bool> {
    let failed = combined_type_aware_gate_failed(check_result, health_result);
    (failed || combined_type_aware_requested(check_result, health_result)).then_some(failed)
}

/// Whether the combined run asked for the type-aware completeness gate at all,
/// preferring the resolved section metadata over the raw project config.
fn combined_type_aware_requested(
    check_result: Option<&CheckResult>,
    health_result: Option<&HealthResult>,
) -> bool {
    let resolved = [
        check_result
            .and_then(|result| result.type_aware_meta.as_ref())
            .and_then(|meta| meta.required_completeness),
        health_result
            .and_then(|result| result.type_aware_meta.as_ref())
            .and_then(|meta| meta.required_completeness),
    ];
    if resolved.iter().any(Option::is_some) {
        return resolved.contains(&Some(
            fallow_types::semantic::SemanticCompletenessRequirement::Complete,
        ));
    }
    check_result
        .map(|result| result.config.type_aware.require)
        .or_else(|| health_result.map(|result| result.config.type_aware.require))
        == Some(fallow_config::TypeAwareRequire::Complete)
}

fn check_json_extras_for_combined(
    result: &CheckResult,
) -> fallow_output::json_output::CheckJsonExtraOutputs {
    let baseline_deltas = result.baseline_deltas.as_ref().map(|deltas| {
        report::build_baseline_deltas_output(
            deltas.total_delta,
            deltas
                .per_category
                .iter()
                .map(|(cat, delta)| (cat.as_str(), delta.current, delta.baseline, delta.delta)),
        )
    });
    fallow_output::json_output::CheckJsonExtraOutputs {
        production: result.config.production(),
        ..report::check_json_extras(
            result.regression.as_ref(),
            baseline_deltas,
            result.baseline_matched,
            result
                .baseline_staleness
                .as_ref()
                .map(|loaded| loaded.to_envelope(0)),
        )
    }
}

fn json_output_error(error: &serde_json::Error) -> ExitCode {
    emit_input_error(
        &format!("JSON serialization error: {error}"),
        OutputFormat::Json,
    )
}

/// Build combined SARIF with one categorized run per completed analysis.
fn build_combined_sarif<'a>(
    check: Option<&'a CheckResult>,
    duplication: Option<&'a DuplicationResult>,
    health: Option<&'a HealthResult>,
) -> fallow_output::SarifDocument<'a> {
    let mut combined = fallow_output::SarifDocument::without_runs();

    if let Some(result) = check {
        let mut sarif = report::dead_code_sarif_document(
            &result.results,
            &result.config.root,
            &result.config.rules,
        );
        let combined_meta = combined_check_type_aware_meta(Some(result), health);
        report::sarif::annotate_type_aware_sarif(sarif.envelope_mut(), combined_meta.as_ref());
        report::sarif::annotate_config_pattern_sarif(
            sarif.envelope_mut(),
            &result.workspace_diagnostics,
        );
        combined.append_runs(sarif, fallow_output::SARIF_CATEGORY_DEAD_CODE);
    }

    if let Some(result) = duplication {
        let input = report::api_duplication_sarif_input(&result.report, &result.config.root);
        // Code scanning closes the alerts of a category only when an upload has
        // a run for it, so a report without findings gives an empty run.
        let sarif = fallow_output::duplication_run_sarif_document(input).unwrap_or_else(|| {
            fallow_output::duplication_sarif_document(input.report, input.root, input.rule_builder)
        });
        combined.append_runs(sarif, fallow_output::SARIF_CATEGORY_DUPLICATION);
    }

    if let Some(result) = health {
        combined.append_runs(
            report::health_sarif_document(&result.report, &result.config.root),
            fallow_output::SARIF_CATEGORY_HEALTH,
        );
    }

    combined
}

/// Print combined SARIF with multiple runs (one per analysis).
fn print_combined_sarif(
    check: Option<&CheckResult>,
    duplication: Option<&DuplicationResult>,
    health: Option<&HealthResult>,
) -> ExitCode {
    let combined = build_combined_sarif(check, duplication, health);
    match report::write_pretty_report(&combined) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => emit_input_error(
            &format!("SARIF serialization error: {e}"),
            OutputFormat::Sarif,
        ),
    }
}

/// Print combined `CodeClimate` output merging all analyses into one JSON array.
fn print_combined_codeclimate(
    check: Option<&CheckResult>,
    duplication: Option<&DuplicationResult>,
    health: Option<&HealthResult>,
) -> ExitCode {
    let findings = build_combined_codeclimate(check, duplication, health);
    match report::write_pretty_report(&findings) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => emit_input_error(
            &format!("CodeClimate serialization error: {e}"),
            OutputFormat::CodeClimate,
        ),
    }
}

fn build_combined_codeclimate(
    check: Option<&CheckResult>,
    duplication: Option<&DuplicationResult>,
    health: Option<&HealthResult>,
) -> Vec<CodeClimateFinding> {
    let mut all_findings = build_combined_codeclimate_findings(check, duplication, health);
    // Rebase at the wire boundary only: the same findings feed the sticky summary,
    // whose diff filter matches on analysis-root-relative paths.
    crate::report::codeclimate::rebase_codeclimate_paths(&mut all_findings);
    all_findings
}

/// Analysis-root-relative CodeClimate issues for every enabled analysis.
///
/// Deliberately un-rebased: the sticky summary filters these against the diff,
/// and the presentation prefix belongs at the wire boundary.
fn build_combined_codeclimate_findings(
    check: Option<&CheckResult>,
    duplication: Option<&DuplicationResult>,
    health: Option<&HealthResult>,
) -> Vec<CodeClimateFinding> {
    let mut all_findings: Vec<CodeClimateFinding> = Vec::new();
    if let Some(result) = check {
        all_findings.extend(fallow_output::build_dead_code_codeclimate(
            &result.results,
            &result.config.root,
            &result.config.rules,
        ));
    }

    if let Some(result) = duplication {
        all_findings.extend(
            fallow_output::duplication_output::build_duplication_codeclimate::<EngineCloneMetadata>(
                &result.report,
                &result.config.root,
            ),
        );
    }

    if let Some(result) = health {
        all_findings.extend(fallow_output::build_health_codeclimate(
            &result.report,
            &result.config.root,
        ));
    }

    all_findings
}

#[cfg(test)]
mod tests {
    use crate::health::HealthPrintFlags;
    use std::process::ExitCode;

    use super::{
        build_combined_codeclimate, combined_machine_success, emit_combined_json_output,
        print_combined_codeclimate, print_combined_sarif,
    };
    use crate::exit_codes::{exit_gate_failed, exit_invalid_input};

    #[test]
    fn combined_machine_success_marks_the_report_as_rendered() {
        assert_eq!(combined_machine_success(ExitCode::SUCCESS), Ok(true));
    }

    #[test]
    fn combined_machine_success_preserves_output_error() {
        let code = exit_invalid_input();

        assert_eq!(combined_machine_success(code), Err(code));
    }

    #[test]
    fn empty_combined_codeclimate_output_is_an_empty_finding_list() {
        assert_eq!(
            fallow_output::codeclimate_findings_to_value(&build_combined_codeclimate(
                None, None, None
            )),
            serde_json::json!([])
        );
    }

    #[test]
    fn empty_combined_machine_printers_succeed() {
        assert_eq!(print_combined_sarif(None, None, None), ExitCode::SUCCESS);
        assert_eq!(
            print_combined_codeclimate(None, None, None),
            ExitCode::SUCCESS
        );
    }

    #[test]
    fn insert_empty_optional_sections_leaves_combined_map_unchanged() {
        let duplication = fallow_output::combined_output::serialize_combined_duplication_json::<
            fallow_engine::duplication::EngineCloneMetadata,
        >(None, std::path::Path::new("."))
        .expect("empty duplication section should serialize");
        let health = fallow_output::combined_output::serialize_combined_health_json(
            None,
            None,
            std::path::Path::new("."),
        )
        .expect("empty health section should serialize");

        assert!(duplication.is_none());
        assert!(health.is_none());
    }

    /// A health result whose type-aware metadata asks for the `complete`
    /// policy and holds a partial query. The resolved config keeps the
    /// default `best-effort` policy, so the two sources disagree.
    fn health_result_with_incomplete_type_aware_meta() -> crate::health::HealthResult {
        let analysis = fallow_engine::health::HealthAnalysisResult {
            branching_by_file: fallow_engine::health::BranchingByFile::default(),
            split_facts_by_file: fallow_engine::health::SplitFactsByFile::default(),
            report: fallow_output::HealthReport::default(),
            grouping: None,
            group_resolver: None,
            config: fallow_config::FallowConfig::default().resolve(
                std::path::PathBuf::from("/project"),
                fallow_config::OutputFormat::Json,
                1,
                true,
                true,
                None,
            ),
            workspace_diagnostics: Vec::new(),
            elapsed: std::time::Duration::default(),
            timings: None,
            type_aware_meta: Some(fallow_types::envelope::TypeAwareMeta {
                required_completeness: Some(
                    fallow_types::semantic::SemanticCompletenessRequirement::Complete,
                ),
                queries: vec![fallow_types::semantic::SemanticQuerySummary {
                    query_id: 0,
                    capability: fallow_types::semantic::SemanticCapability::TypeCoupling,
                    assertion: "type coupling".to_string(),
                    status: fallow_types::semantic::SemanticCompleteness::Partial,
                    reason_code: None,
                    total_evidence_count: 0,
                    truncated: false,
                    input_gaps: Vec::new(),
                    omissions: Vec::new(),
                    actions: Vec::new(),
                }],
                ..Default::default()
            }),
            coverage_gaps_has_findings: false,
            coverage_gaps_has_error_findings: false,
            should_fail_on_coverage_gaps: false,
            changed_files_analyzed: None,
            judged_threshold_overrides: None,
            findings_gate: fallow_engine::health::HealthFindingsGate::default(),
            unmeasured_score_points: 0.0,
        };
        crate::health::HealthResult {
            analysis,
            saved_baseline_mode: fallow_output::BaselineMode::default(),
        }
    }

    /// The health section of the bare run applies the type-aware gate, and
    /// the run publishes a `type-aware-require` entry. When the section exits
    /// 1 on that gate, the entry fails too and the exit-reason line names it.
    #[test]
    fn the_type_aware_gate_entry_agrees_with_the_health_section_exit() {
        let health = health_result_with_incomplete_type_aware_meta();
        let section_code = crate::health::print_health_result(
            &health,
            crate::health::HealthPrintOptions {
                flags: fallow_types::flag_set!(HealthPrintFlags {
                    QUIET: true,
                    SUMMARY_HEADING: true,
                    SKIP_SCORE_AND_TREND: true,
                }),
                gates: fallow_engine::health::HealthGateOptions::default(),
                baseline_path: None,
                type_aware_scope: Some("health"),
                json_style: crate::json_style::JsonStyle::Compact,
            },
        );
        assert_eq!(section_code, exit_gate_failed());

        assert!(super::combined_type_aware_gate_failed(None, Some(&health)));
        let gates = super::combined_gate_outcomes(
            None,
            None,
            Some(&health),
            super::CombinedGateFlags {
                fail_on_stale_baseline: false,
            },
        );
        let entry = gates
            .as_ref()
            .and_then(|gates| gates.get(&fallow_output::GateName::TypeAwareRequire))
            .expect("the run publishes the type-aware gate entry");
        assert_eq!(entry.status, fallow_output::GateStatus::Fail);
        let line =
            crate::report::gate_outcome_text::exit_reason_line(gates.as_ref(), 1, false, &[]);
        assert!(
            line.as_deref()
                .is_some_and(|line| line.contains("type-aware-require")),
            "{line:?}"
        );
    }

    #[test]
    fn emit_combined_json_output_can_attach_empty_meta() {
        let combined = serde_json::json!({
            "kind": "combined",
            "schema_version": 7,
            "version": env!("CARGO_PKG_VERSION"),
            "elapsed_ms": 0,
        });

        assert_eq!(
            emit_combined_json_output(combined, crate::json_style::JsonStyle::Compact),
            ExitCode::SUCCESS
        );
    }

    #[test]
    fn check_failure_label_names_the_section_and_counts_in_the_right_number() {
        use super::check_failure_label;
        assert_eq!(
            check_failure_label("dead-code", 1, None),
            "dead-code (1 finding)"
        );
        assert_eq!(
            check_failure_label("architecture", 3, None),
            "architecture (3 findings)"
        );
        assert_eq!(
            check_failure_label("dead-code", 2, Some(1)),
            "dead-code (2 findings, +1 since baseline)"
        );
        assert_eq!(
            check_failure_label("dead-code", 1, Some(0)),
            "dead-code (1 finding, \u{00b1}0 since baseline)"
        );
        assert_eq!(
            check_failure_label("dead-code", 4, Some(-2)),
            "dead-code (4 findings, -2 since baseline)"
        );
    }

    #[test]
    fn duplication_failure_label_counts_in_the_right_number() {
        use super::duplication_failure_label;
        assert_eq!(
            duplication_failure_label(Some(1), 0, 0),
            "duplication (1 clone group)"
        );
        assert_eq!(
            duplication_failure_label(Some(2), 0, 0),
            "duplication (2 clone groups)"
        );
        assert_eq!(
            duplication_failure_label(None, 1, 0),
            "duplication (1 stale suppression)"
        );
        assert_eq!(
            duplication_failure_label(Some(2), 3, 0),
            "duplication (2 clone groups, 3 stale suppressions)"
        );
    }

    #[test]
    fn health_failure_label_drops_the_count_when_only_coverage_gaps_fail() {
        use super::health_failure_label;
        assert_eq!(health_failure_label(3), "health (3 above threshold)");
        assert_eq!(health_failure_label(0), "health");
    }

    /// Clone groups without a failed duplication gate, and health findings
    /// that do not block, leave the analysis out of the `Failed:` line.
    #[test]
    fn failed_analyses_follow_the_failing_gates_only() {
        use super::{FailedAnalyses, failed_analyses_from_gates};
        use fallow_output::{GateName, GateOutcome, GateOutcomes, GateStatus};
        let mut gates = GateOutcomes::new();
        gates.insert(
            GateName::ErrorSeverityFindings,
            GateOutcome::new(GateStatus::Fail, true),
        );
        gates.insert(
            GateName::DuplicationFindings,
            GateOutcome::new(GateStatus::Fail, false),
        );
        gates.insert(
            GateName::HealthFindings,
            GateOutcome::new(GateStatus::Pass, true),
        );
        assert_eq!(
            failed_analyses_from_gates(&gates),
            FailedAnalyses {
                dead_code: true,
                duplication: false,
                health: false,
            }
        );
    }
}
