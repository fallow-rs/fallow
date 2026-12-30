use crate::check::{CheckResultFlags, PrintCheckFlags};
use crate::duplication::{
    DuplicationRenderFlags, DuplicationRenderOptions, DuplicationResult, print_duplication_result,
};
use crate::health::HealthPrintFlags;
use fallow_engine::audit::{audit_keys, audit_run};
use fallow_engine::duplication::{CloneFingerprintSet, EngineCloneMetadata};
use std::io::IsTerminal;
use std::process::ExitCode;

use crate::report::colorize::Colorize;
use fallow_config::{AuditGate, OutputFormat, Severity};
use fallow_output::audit_output::{
    AuditJsonHeaderInput, AuditJsonOutputInput, AuditSarifOutputInput, AuditSarifSelectedRuns,
};
use fallow_output::duplication_output::DuplicationReportPayload;
use fallow_output::{
    AUDIT_SCHEMA_VERSION, AuditDisplayGate, AuditDisplaySeverity, AuditStylingContextLabelInput,
    PrDecisionConclusion,
};
use fallow_types::envelope::{ElapsedMs, SchemaVersion, ToolVersion};
use fallow_types::results::AnalysisResults;

use crate::error::emit_input_error;
use crate::exit_codes::exit_invalid_input;
use crate::report::sink::{etextln, outln, textln};
use crate::report::{self, ci::pr_comment::RunEvidence, plural};

use super::keys::{
    annotate_dead_code_json, annotate_domain_demotions_json, annotate_domain_json,
    annotate_duplication_json, annotate_health_json, annotate_stale_suppressions_json,
};
use super::{AuditResult, AuditSummary, AuditVerdict, DupeDemotionDiffSource};
use complexity_notes::worsened_note_label;
use inherited_count::{gate_excluded_inherited, pass_finding_noun};

#[path = "audit_output_codeclimate.rs"]
mod codeclimate;
#[path = "audit_complexity_notes.rs"]
mod complexity_notes;
#[path = "audit_inherited_count.rs"]
mod inherited_count;
#[path = "audit_verdict_line.rs"]
mod verdict_line;
pub use verdict_line::print_audit_summary;
use verdict_line::{fail_on_findings_reason, print_audit_verdict_line};
#[path = "audit_parse_error.rs"]
mod parse_error;
use parse_error::audit_parse_error_outcome;
#[path = "audit_quiet.rs"]
mod quiet;
#[cfg(test)]
use codeclimate::build_audit_codeclimate;
use codeclimate::{audit_gate_policy, build_audit_codeclimate_findings, print_audit_codeclimate};
pub use quiet::print_audit_report;

/// Print audit results and return the appropriate exit code.
pub fn print_audit_result(result: &AuditResult, quiet: bool, explain: bool) -> ExitCode {
    print_audit_result_with_style(
        result,
        quiet,
        explain,
        crate::json_style::JsonStyle::Compact,
    )
}

pub fn print_audit_result_with_style(
    result: &AuditResult,
    quiet: bool,
    explain: bool,
    json_style: crate::json_style::JsonStyle,
) -> ExitCode {
    let gates_exit_code =
        fallow_engine::programmatic::gates::exit_code(audit_gate_outcomes(result).as_ref());
    print_audit_with_exit_code(result, quiet, explain, json_style, gates_exit_code)
}

/// Print the audit report of `audit --brief` in a format that the brief does
/// not render itself. The brief is advisory, so a review envelope states the
/// exit code of the brief and not the exit code of the audit gates.
pub fn print_audit_result_for_brief(result: &AuditResult, quiet: bool, explain: bool) -> ExitCode {
    print_audit_with_exit_code(
        result,
        quiet,
        explain,
        crate::json_style::JsonStyle::Compact,
        super::type_aware_require_code(result.type_aware_meta()),
    )
}

/// Print the report and the gate failures, and return `exit_code`. A review
/// envelope states the same `exit_code`.
fn print_audit_with_exit_code(
    result: &AuditResult,
    quiet: bool,
    explain: bool,
    json_style: crate::json_style::JsonStyle,
    exit_code: u8,
) -> ExitCode {
    let format_exit = print_audit_format(result, quiet, explain, json_style, exit_code);

    if format_exit != ExitCode::SUCCESS {
        return format_exit;
    }

    let parse_error = audit_parse_error_outcome(result);
    let parse_error_failed = parse_error
        .as_ref()
        .is_some_and(fallow_output::GateOutcome::fails_run);
    if let Some(outcome) = parse_error.as_ref().filter(|_| parse_error_failed) {
        crate::gates::print_parse_error_gate_failure(&outcome.files);
    }
    let weakening_failed = result
        .weakening_gate
        .as_ref()
        .is_some_and(|gate| gate.fails(result.shallow_clone_without_base));
    if let Some(gate) = result.weakening_gate.as_ref().filter(|_| weakening_failed) {
        super::weakening_gate::print_failure(gate);
    }

    ExitCode::from(exit_code)
}

/// The gate status of an audit verdict.
const fn audit_verdict_status(verdict: AuditVerdict) -> fallow_output::GateStatus {
    match verdict {
        AuditVerdict::Pass => fallow_output::GateStatus::Pass,
        AuditVerdict::Warn => fallow_output::GateStatus::Warn,
        AuditVerdict::Fail => fallow_output::GateStatus::Fail,
    }
}

/// The audit run's rule-severity verdict, for the envelope's `gate_outcomes`.
pub(super) fn audit_gate_outcomes(result: &AuditResult) -> Option<fallow_output::GateOutcomes> {
    // A shallow clone can leave no base to compare. The command returns 2
    // after it writes the report with a skipped verdict.
    let verdict = if result.shallow_clone_without_base {
        fallow_output::GateStatus::Skipped
    } else {
        audit_verdict_status(result.verdict)
    };
    crate::gates::audit_gate_outcomes(
        verdict,
        audit_loaded_any_baseline(result),
        result
            .check
            .as_ref()
            .and_then(|check| check.type_aware_meta.as_ref()),
        result.check.as_ref().is_some_and(|check| {
            check
                .config
                .runtime
                .contains(fallow_config::ResolvedConfigFlags::SEMANTIC_REFINABLE_CAPPED)
        }),
        audit_parse_error_outcome(result),
        result
            .weakening_gate
            .as_ref()
            .map(|gate| gate.outcome(result.shallow_clone_without_base)),
    )
}

/// Whether this audit loaded any of its three baselines.
///
/// Read from the sub-pass results rather than from the options, because audit
/// resolves all three from project config as well as from flags, so an audit
/// can load a baseline with no flag at all.
fn audit_loaded_any_baseline(result: &AuditResult) -> bool {
    result
        .check
        .as_ref()
        .is_some_and(|check| check.baseline_staleness.is_some())
        || result
            .duplication
            .as_ref()
            .is_some_and(|duplication| duplication.baseline_staleness.is_some())
        || result
            .health
            .as_ref()
            .is_some_and(|health| health.report.summary.baseline_staleness.is_some())
}

fn audit_decision_conclusion(verdict: AuditVerdict) -> PrDecisionConclusion {
    match verdict {
        AuditVerdict::Pass => PrDecisionConclusion::Success,
        AuditVerdict::Warn => PrDecisionConclusion::Neutral,
        AuditVerdict::Fail => PrDecisionConclusion::Failure,
    }
}

fn print_audit_format(
    result: &AuditResult,
    quiet: bool,
    explain: bool,
    json_style: crate::json_style::JsonStyle,
    exit_code: u8,
) -> ExitCode {
    // Human, compact and markdown go through the dead-code printer, which
    // prints its own config pattern notes.
    if !matches!(
        result.output,
        OutputFormat::Human | OutputFormat::Compact | OutputFormat::Markdown
    ) && let Some(check) = result.check.as_ref()
    {
        report::config_pattern_text::print_stderr_notes(
            &check.workspace_diagnostics,
            result.output,
            quiet,
        );
    }
    match result.output {
        OutputFormat::Json => print_audit_json(result, json_style),
        OutputFormat::Human
            if matches!(json_style, crate::json_style::JsonStyle::Summary { .. }) =>
        {
            print_audit_summary(result);
            ExitCode::SUCCESS
        }
        OutputFormat::Human | OutputFormat::Compact | OutputFormat::Markdown => {
            print_audit_human(result, quiet, explain, result.output);
            crate::report::sink::mark_rendered();
            ExitCode::SUCCESS
        }
        OutputFormat::Sarif => print_audit_sarif(result),
        OutputFormat::CodeClimate => print_audit_codeclimate(result),
        OutputFormat::PrCommentGithub => {
            print_audit_pr_comment(result, report::ci::pr_comment::Provider::Github)
        }
        OutputFormat::PrCommentGitlab => {
            print_audit_pr_comment(result, report::ci::pr_comment::Provider::Gitlab)
        }
        OutputFormat::ReviewGithub => {
            print_audit_review(result, report::ci::pr_comment::Provider::Github, exit_code)
        }
        OutputFormat::ReviewGitlab => {
            print_audit_review(result, report::ci::pr_comment::Provider::Gitlab, exit_code)
        }
        OutputFormat::GithubAnnotations | OutputFormat::GithubSummary => {
            print_audit_github_format(result)
        }
        OutputFormat::Badge => {
            errln!("Error: badge format is not supported for the audit command");
            exit_invalid_input()
        }
    }
}

/// Render the audit result in a GitHub-native format from the same audit
/// JSON envelope `--format json` serializes.
fn print_audit_github_format(result: &AuditResult) -> ExitCode {
    let envelope = match build_audit_json_output(result) {
        Ok(envelope) => envelope,
        Err(code) => return code,
    };
    let root = audit_render_root(result);
    if matches!(result.output, OutputFormat::GithubSummary) {
        report::github_summary::print_summary(
            report::github_annotations::EnvelopeKind::Audit,
            &envelope,
            &root,
        )
    } else {
        report::github_annotations::print_annotations(
            report::github_annotations::EnvelopeKind::Audit,
            &envelope,
            &root,
        )
    }
}

/// The analysis root for path rebasing: audit results carry it on the
/// per-analysis configs (all three share one root when present).
fn audit_render_root(result: &AuditResult) -> std::path::PathBuf {
    result
        .check
        .as_ref()
        .map(|r| &r.config.root)
        .or_else(|| result.health.as_ref().map(|r| &r.config.root))
        .or_else(|| result.duplication.as_ref().map(|r| &r.config.root))
        .cloned()
        .unwrap_or_else(|| std::path::PathBuf::from("."))
}

/// The status note of the pull request comment and the review envelope.
fn audit_ci_status_note(
    result: &AuditResult,
    incomplete: bool,
    gates: Option<&fallow_output::GateOutcomes>,
) -> Option<String> {
    report::ci_status_note(
        incomplete.then_some(report::ci::TYPE_AWARE_INCOMPLETE_MESSAGE),
        audit_baseline_advisory(result).as_deref(),
        gates,
        // Audit publishes no `request_outcomes`: it exits 2 rather than widen
        // when its base ref will not resolve, and it states its own scope
        // through `base_ref` and `base_description`. It has no `--group-by`
        // either.
        None,
        None,
    )
}

fn print_audit_pr_comment(
    result: &AuditResult,
    provider: report::ci::pr_comment::Provider,
) -> ExitCode {
    let issues = build_audit_codeclimate_findings(result);
    let incomplete = report::ci::required_type_aware_incomplete(
        result
            .check
            .as_ref()
            .and_then(|check| check.type_aware_meta.as_ref()),
    );
    let conclusion = if incomplete {
        PrDecisionConclusion::Failure
    } else {
        audit_decision_conclusion(result.verdict)
    };
    let gates = audit_gate_outcomes(result);
    let note = audit_ci_status_note(result, incomplete, gates.as_ref());
    report::ci::pr_comment::print_pr_comment_from_codeclimate_findings(
        "audit",
        provider,
        &issues,
        Some(conclusion),
        report::ci::pr_comment::PrCommentStatus {
            message: note.as_deref(),
            gates: &report::gate_outcome_text::gate_rows_for_gates(gates.as_ref()),
            config_patterns: audit_config_patterns(result),
            audit_gate: Some(audit_gate_policy(result)),
            evidence: RunEvidence::of_run(result.changed_files_count == 0, 0),
        },
    )
}

fn print_audit_review(
    result: &AuditResult,
    provider: report::ci::pr_comment::Provider,
    exit_code: u8,
) -> ExitCode {
    let issues = build_audit_codeclimate_findings(result);
    let incomplete = report::ci::required_type_aware_incomplete(
        result
            .check
            .as_ref()
            .and_then(|check| check.type_aware_meta.as_ref()),
    );
    let conclusion = if incomplete {
        PrDecisionConclusion::Failure
    } else {
        audit_decision_conclusion(result.verdict)
    };
    let gates = audit_gate_outcomes(result);
    let note = audit_ci_status_note(result, incomplete, gates.as_ref());
    report::ci::review::print_review_envelope_from_codeclimate_findings_with_conclusion(
        "audit",
        provider,
        &issues,
        conclusion,
        report::ci::review::ReviewSummaryNotes {
            message: note.as_deref(),
            config_patterns: audit_config_patterns(result),
            audit_gate: Some(audit_gate_policy(result)),
            gates: &report::gate_outcome_text::gate_rows_for_gates(gates.as_ref()),
            exit_code,
        },
    )
}

/// The dead-code diagnostics of an audit, which hold its unmatched config
/// patterns. Empty when the dead-code section did not run.
fn audit_config_patterns(result: &AuditResult) -> &[fallow_config::WorkspaceDiagnostic] {
    result
        .check
        .as_ref()
        .map_or(&[], |check| check.workspace_diagnostics.as_slice())
}

/// The advisory for the baselines this audit loaded, rendered off the same
/// section shape its JSON envelope publishes.
///
/// Built as that shape rather than passed object by object, because
/// `fallow report --from` renders the saved audit envelope through the shared
/// reader and the two must not each decide how three baselines read. Every
/// audit narrows to the files that changed against its base, so in practice
/// all three objects are change-scoped and this stays silent; building the
/// shape rather than trusting that keeps the two paths identical if one ever
/// is not.
fn audit_baseline_advisory(result: &AuditResult) -> Option<String> {
    let mut sections = serde_json::Map::new();
    if let Some(staleness) = result
        .check
        .as_ref()
        .and_then(|check| check.baseline_staleness.as_ref())
    {
        sections.insert(
            "dead_code".to_owned(),
            serde_json::json!({ "baseline_staleness": staleness.to_envelope(0) }),
        );
    }
    if let Some(staleness) = result
        .duplication
        .as_ref()
        .and_then(|duplication| duplication.baseline_staleness.as_ref())
    {
        sections.insert(
            "duplication".to_owned(),
            serde_json::json!({ "baseline_staleness": staleness.to_envelope(0) }),
        );
    }
    if let Some(staleness) = result
        .health
        .as_ref()
        .and_then(|health| health.report.summary.baseline_staleness.as_ref())
    {
        sections.insert(
            "complexity".to_owned(),
            serde_json::json!({ "summary": { "baseline_staleness": staleness } }),
        );
    }
    report::baseline_advisory_text::advisory_line(&serde_json::Value::Object(sections))
}

fn print_audit_human(result: &AuditResult, quiet: bool, explain: bool, output: OutputFormat) {
    let show_headers = matches!(output, OutputFormat::Human) && !quiet;

    if !quiet {
        let scope = format_scope_line(result);
        errln!();
        etextln!("{scope}");
    }

    // Preamble, not epilogue: check and the combined run both print these
    // before their findings, and wedged between audit's two result lines it was
    // the same note in the least scannable place on the page. Audit prints the
    // discovery note, so it prints the unflagged line too: a green verdict over
    // a tree nothing was read from is most expensive on the CI-gating surface.
    if let Some(ref check) = result.check {
        crate::discovery_note::print_all_source_excluded_warning(
            &check.workspace_diagnostics,
            check.discovered_file_count,
            check.flags.contains(CheckResultFlags::EXPLAIN_SKIPPED),
            quiet,
            check.config.output,
        );
        crate::discovery_note::print_default_ignore_exclusion_note(
            &check.config.root,
            &check.workspace_diagnostics,
            check.flags.contains(CheckResultFlags::EXPLAIN_SKIPPED),
            quiet,
            check.config.output,
        );
    }

    let has_check_findings = result.summary.dead_code_findings > 0;
    let has_health_findings = quiet::complexity_section_has_rows(result, quiet);
    let has_dupe_groups = quiet::duplication_section_has_rows(result);
    // Styling is verdict-neutral but must still surface when it is the ONLY
    // signal (a project clean of dead-code/complexity/duplication but with styling
    // candidates), else the styling summary is invisible on the common case.
    let has_styling = result.health.as_ref().is_some_and(|h| {
        !h.report.styling_findings.is_empty()
            || h.report.css_analytics.as_ref().is_some_and(|c| {
                fallow_output::styling_candidate_count(&c.summary) > 0
                    || c.summary.keyframes_unchecked > 0
            })
    });

    let has_diff_risk = !result.diff_risk.is_empty();

    if has_check_findings || has_health_findings || has_dupe_groups || has_styling || has_diff_risk
    {
        print_audit_findings(result, quiet, explain, show_headers);
    } else if quiet {
        quiet::print_quiet_empty_state(output);
    }

    // Outside the findings sections: the common case is a change that
    // cleared its only finding, which leaves no section to print.
    if !quiet {
        super::cleared_complexity::print_section(result, show_headers);
        print_audit_workspace_changes_section(result, show_headers);
    }

    if !has_dupe_groups && let Some(ref duplication) = result.duplication {
        crate::duplication::print_default_ignore_note(duplication, quiet);
        crate::duplication::print_audit_min_occurrences_note(duplication, quiet);
    }

    print_audit_edited_accepted_clones(result);

    if !quiet {
        print_audit_status_line(result);
    }
}

/// Print the per-analysis findings sections (dead code, duplication, complexity)
/// plus the explain tip and vital signs, with section headers when enabled.
pub fn print_audit_findings(result: &AuditResult, quiet: bool, explain: bool, show_headers: bool) {
    print_audit_explain_tip(show_headers);

    if result.verdict != AuditVerdict::Fail && !quiet {
        print_audit_vital_signs(result);
    }

    if result.summary.dead_code_findings > 0
        && let Some(ref check) = result.check
    {
        print_audit_dead_code_section(check, quiet, explain, show_headers);
    }

    if quiet::duplication_section_has_rows(result)
        && let Some(ref duplication) = result.duplication
    {
        print_audit_duplication_section(duplication, quiet, explain, show_headers);
        if explain {
            print_audit_demoted_groups(result, duplication);
        }
    }

    if quiet::complexity_section_has_rows(result, quiet)
        && let Some(ref health) = result.health
    {
        print_audit_complexity_section(health, quiet, explain, show_headers);
        complexity_notes::print_audit_worsened_section(result, health, show_headers);
        complexity_notes::print_audit_test_file_section(result, health, show_headers);
    }

    print_audit_styling_summary(result, show_headers);
    print_audit_diff_risk_section(result, show_headers);
}

/// Diff-risk section: one line for each finding, with its rule, location and
/// evidence. The rules report facts about the change itself.
fn print_audit_diff_risk_section(result: &AuditResult, show_headers: bool) {
    if result.diff_risk.is_empty() {
        return;
    }
    match result.output {
        OutputFormat::Compact => {
            for line in
                fallow_output::compact_output::build_diff_risk_compact_lines(&result.diff_risk)
            {
                textln!("{line}");
            }
        }
        OutputFormat::Markdown => {
            outln!(
                "{}",
                fallow_output::build_diff_risk_markdown(&result.diff_risk)
            );
        }
        _ => {
            print_audit_section_header(
                show_headers,
                "── Diff risk ──────────────────────────────────────",
            );
            for line in diff_risk_lines(&result.diff_risk) {
                textln!("{line}");
            }
        }
    }
}

/// The advisory workspace changes: new workspace packages and new internal
/// workspace dependencies. They never change the verdict or the exit code.
fn print_audit_workspace_changes_section(result: &AuditResult, show_headers: bool) {
    let changes = &result.workspace_changes;
    if changes.is_empty() || !matches!(result.output, OutputFormat::Human) {
        return;
    }
    print_audit_section_header(
        show_headers,
        "── Workspace changes ──────────────────────────────",
    );
    outln!("  Facts about the change. They are not findings, do not gate, and need no action.");
    for line in super::manifest_deltas::workspace_change_lines(
        &changes.workspace_package_added,
        &changes.workspace_dependency_added,
    ) {
        textln!("{line}");
    }
}

/// The human lines of the diff-risk section, without color.
fn diff_risk_lines(report: &fallow_output::DiffRiskReport) -> Vec<String> {
    report
        .findings
        .iter()
        .map(|finding| {
            let location = finding.line.map_or_else(
                || finding.path.clone(),
                |line| format!("{}:{line}", finding.path),
            );
            let label = finding.kind.map_or_else(
                || finding.rule.code().to_owned(),
                |kind| format!("{} ({})", finding.rule.code(), kind.code()),
            );
            format!(
                "  {location}  {label} [{}]  {}",
                finding.severity.code(),
                finding.evidence
            )
        })
        .collect()
}

fn print_audit_dead_code_section(
    check: &crate::check::CheckResult,
    quiet: bool,
    explain: bool,
    show_headers: bool,
) {
    print_audit_section_header(
        show_headers,
        "── Dead Code ──────────────────────────────────────",
    );
    let _ = crate::check::print_check_result(
        check,
        crate::check::PrintCheckOptions {
            flags: fallow_types::flag_set!(PrintCheckFlags {
                QUIET: quiet,
                EXPLAIN: explain,
                SUMMARY_HEADING: true,
            }),
            group_by: None,
            top: None,
            type_aware_scope: None,
            json_style: crate::json_style::JsonStyle::Compact,
            architecture_layout: crate::report::ArchitectureLayout::Embedded,
        },
    );
}

fn print_audit_duplication_section(
    duplication: &DuplicationResult,
    quiet: bool,
    explain: bool,
    show_headers: bool,
) {
    print_audit_section_header(
        show_headers,
        "── Duplication ────────────────────────────────────",
    );
    let _ = print_duplication_result(&DuplicationRenderOptions {
        result: duplication,
        flags: fallow_types::flag_set!(DuplicationRenderFlags {
            QUIET: quiet,
            EXPLAIN: explain,
            SUMMARY_HEADING: true,
        }),
        // The audit prints its own final status line.
        run_failed_parse_files: 0,
        json_style: crate::json_style::JsonStyle::Compact,
    });
}

/// Show replacement keys even with `--quiet`. Audit accepts edited copies,
/// but `fallow duplication` needs the new text fingerprints in `duplication.ignoredClones`.
fn print_audit_edited_accepted_clones(result: &AuditResult) {
    let Some(comparison) = result.comparison.as_ref() else {
        return;
    };
    for region in comparison
        .dupe_regions
        .regions()
        .iter()
        .filter(|region| !region.ignore_hint.is_empty())
    {
        outln!(
            "  {}",
            format!(
                "edited accepted clone: duplication.ignoredClones entry {} still accepts it in this audit; replace it with {}",
                region.accepted_by.join(", "),
                region.ignore_hint.join(", ")
            )
            .dimmed()
        );
    }
}

/// Show which diff made each introduced clone count as inherited.
fn print_audit_demoted_groups(result: &AuditResult, duplication: &DuplicationResult) {
    let Some(comparison) = result.comparison.as_ref() else {
        return;
    };
    if matches!(
        result.dupe_demotion_diff_source,
        Some(DupeDemotionDiffSource::Skipped)
    ) {
        outln!("  {}", "demotion check skipped: no diff available".dimmed());
        return;
    }
    if comparison.duplication.demoted_count() == 0 {
        return;
    }
    let root = &duplication.config.root;
    let fingerprints = CloneFingerprintSet::from_groups(&duplication.report.clone_groups);
    let rule = fallow_output::duplication_output::CloneDemotionReason::NoAddedLines.wire_name();
    let gate = serde_json::to_value(result.attribution.gate)
        .ok()
        .and_then(|value| value.as_str().map(str::to_owned))
        .unwrap_or_default();
    let demoted_groups: Vec<&fallow_types::duplication::CloneGroup> = duplication
        .report
        .clone_groups
        .iter()
        .zip(comparison.duplication.demoted())
        .filter_map(|(group, demoted)| demoted.then_some(group))
        .collect();
    let cap = crate::report::MAX_CLONE_GROUPS;
    for group in demoted_groups.iter().take(cap) {
        let locations: Vec<String> = group
            .instances
            .iter()
            .map(|instance| {
                format!(
                    "{}:{}-{}",
                    crate::report::format_display_path(&instance.file, root),
                    instance.start_line,
                    instance.end_line
                )
            })
            .collect();
        outln!(
            "  {}",
            format!(
                "demoted {} ({}): no instance overlaps an added line (rule: {rule}, gate: {gate})",
                fingerprints.fingerprint_for_group(group),
                locations.join(", ")
            )
            .dimmed()
        );
    }
    if demoted_groups.len() > cap {
        let more = demoted_groups.len() - cap;
        outln!(
            "  {}",
            format!("... and {more} more demoted clone group{}", plural(more)).dimmed()
        );
    }
    let source = result
        .dupe_demotion_diff_source
        .as_ref()
        .map_or_else(|| "unknown".to_string(), |s| s.label(&result.base_ref));
    outln!("  {}", format!("demotion diff source: {source}").dimmed());
}

fn print_audit_complexity_section(
    health: &crate::health::HealthResult,
    quiet: bool,
    explain: bool,
    show_headers: bool,
) {
    print_audit_section_header(
        show_headers,
        "── Complexity ─────────────────────────────────────",
    );
    let _ = crate::health::print_health_result(
        health,
        crate::health::HealthPrintOptions {
            flags: fallow_types::flag_set!(HealthPrintFlags {
                QUIET: quiet,
                EXPLAIN: explain,
                SUMMARY_HEADING: true,
            }),
            gates: fallow_engine::health::HealthGateOptions::default(),
            baseline_path: None,
            type_aware_scope: None,
            json_style: crate::json_style::JsonStyle::Compact,
        },
    );
}

/// Styling section in the audit view: the graduated, agent-actionable styling
/// FINDINGS (top-N per the noise budget), falling back to a candidate count for
/// the not-yet-graduated descriptive candidates. Verdict-neutral; deliberately NOT
/// the A-F styling grade (that stays in `fallow health` for trending, per plan).
fn print_audit_styling_summary(result: &AuditResult, show_headers: bool) {
    /// Noise budget: findings shown per the audit view (the rest via `--css`).
    const FIX_CONFIDENTLY_TOP_N: usize = 5;
    const VERIFY_FIRST_TOP_N: usize = 3;
    let Some(ref health) = result.health else {
        return;
    };
    let findings = &health.report.styling_findings;
    let descriptive = health.report.css_analytics.as_ref().map_or(0, |css| {
        fallow_output::styling_candidate_count(&css.summary)
    });
    let unchecked_keyframes = health
        .report
        .css_analytics
        .as_ref()
        .and_then(|css| fallow_output::keyframes_unchecked_clause(&css.summary));
    if findings.is_empty() && descriptive == 0 && unchecked_keyframes.is_none() {
        return;
    }
    print_audit_section_header(
        show_headers,
        "── Styling ────────────────────────────────────────",
    );
    if let Some(clause) = unchecked_keyframes {
        textln!("  @keyframes: {clause}");
    }
    if findings.is_empty() && descriptive == 0 {
        return;
    }
    if findings.is_empty() {
        // Only not-yet-graduated descriptive candidates (dead surface, etc.).
        let noun = if descriptive == 1 {
            "candidate"
        } else {
            "candidates"
        };
        outln!(
            "  {descriptive} styling {noun} {}",
            "(run `fallow health --css` for detail)".dimmed()
        );
        return;
    }
    let groups = build_audit_styling_groups(findings);
    let show_group_labels = !groups.fix_confidently.is_empty() && !groups.verify_first.is_empty();
    print_audit_styling_group(
        result,
        "Fix confidently",
        &groups.fix_confidently,
        FIX_CONFIDENTLY_TOP_N.max(groups.gated_count),
        show_group_labels,
    );
    print_audit_styling_group(
        result,
        "Verify first",
        &groups.verify_first,
        VERIFY_FIRST_TOP_N.max(groups.gated_count),
        show_group_labels,
    );
    outln!(
        "  {}",
        "(run `fallow audit --format json` for full styling detail)".dimmed()
    );
}

struct AuditStylingGroups<'a> {
    gated_count: usize,
    fix_confidently: Vec<&'a fallow_output::StylingFinding>,
    verify_first: Vec<&'a fallow_output::StylingFinding>,
}

fn build_audit_styling_groups(
    findings: &[fallow_output::StylingFinding],
) -> AuditStylingGroups<'_> {
    let mut sorted: Vec<_> = findings.iter().collect();
    sort_audit_styling_findings(&mut sorted);
    let gated_count = sorted
        .iter()
        .filter(|finding| audit_run::styling_finding_gates(finding))
        .count();
    let fix_confidently = sorted
        .iter()
        .copied()
        .filter(|finding| styling_finding_is_fix_confidently(finding))
        .collect();
    let verify_first = sorted
        .iter()
        .copied()
        .filter(|finding| !styling_finding_is_fix_confidently(finding))
        .collect();

    AuditStylingGroups {
        gated_count,
        fix_confidently,
        verify_first,
    }
}

fn sort_audit_styling_findings(findings: &mut [&fallow_output::StylingFinding]) {
    findings.sort_by(|a, b| {
        audit_run::styling_finding_gates(b)
            .cmp(&audit_run::styling_finding_gates(a))
            .then_with(|| a.path.cmp(&b.path))
            .then_with(|| a.line.cmp(&b.line))
            .then_with(|| a.code.cmp(&b.code))
            .then_with(|| a.value.cmp(&b.value))
    });
}

fn print_audit_styling_group(
    result: &AuditResult,
    label: &str,
    findings: &[&fallow_output::StylingFinding],
    top_n: usize,
    show_label: bool,
) {
    if findings.is_empty() {
        return;
    }
    if show_label {
        outln!("  {}", label.bold());
    }
    let gated_count = findings
        .iter()
        .filter(|finding| audit_run::styling_finding_gates(finding))
        .count();
    let visible_count = top_n.max(gated_count);
    let indent = if show_label { "    " } else { "  " };
    for finding in findings.iter().take(visible_count) {
        outln!(
            "{}{}  {}  {}  {}",
            indent,
            format!("{}:{}", finding.path, finding.line).dimmed(),
            finding.code,
            fallow_output::display_text(&finding.value),
            styling_finding_audit_context(result, finding).dimmed()
        );
    }
    let hidden = findings.len().saturating_sub(visible_count);
    if hidden > 0 {
        let noun = if hidden == 1 { "finding" } else { "findings" };
        outln!(
            "{}{}",
            indent,
            format!("+ {hidden} more styling {noun}").dimmed()
        );
    }
}

fn styling_finding_is_fix_confidently(finding: &fallow_output::StylingFinding) -> bool {
    matches!(
        finding.agent_disposition,
        Some(fallow_output::StylingAgentDisposition::FixConfidently)
    ) || matches!(
        finding.confidence,
        Some(fallow_output::StylingFindingConfidence::High)
    )
}

/// The rule label and the severity of a styling finding. The severity is the
/// `effective_severity` of the finding, so it includes `overrides[].rules`.
fn styling_finding_rule_context(finding: &fallow_output::StylingFinding) -> (String, Severity) {
    let severity = match finding.effective_severity {
        fallow_output::StylingFindingSeverity::Warn => Severity::Warn,
        fallow_output::StylingFindingSeverity::Error => Severity::Error,
    };
    (format!("rules.{}", finding.code), severity)
}

fn styling_finding_audit_context(
    result: &AuditResult,
    finding: &fallow_output::StylingFinding,
) -> String {
    let (rule, severity) = styling_finding_rule_context(finding);
    if result.health.is_none() {
        return styling_finding_audit_context_label(severity, &rule, None, result.attribution.gate);
    }
    // The audit run sets the typed flag for each styling finding when it has
    // a base snapshot.
    let base_state = result.base_snapshot.as_ref().map(|_| {
        if finding.internal.introduced == Some(false) {
            format!(
                "inherited styling debt from {}",
                short_base_ref(&result.base_ref)
            )
        } else {
            format!(
                "introduced design-system drift since {}",
                short_base_ref(&result.base_ref)
            )
        }
    });
    styling_finding_audit_context_label(
        severity,
        &rule,
        base_state.as_deref(),
        result.attribution.gate,
    )
}

fn styling_finding_audit_context_label(
    severity: Severity,
    rule: &str,
    base_state: Option<&str>,
    gate: AuditGate,
) -> String {
    fallow_output::styling_audit_context_label(AuditStylingContextLabelInput {
        severity: audit_display_severity(severity),
        rule,
        base_state,
        gate: audit_display_gate(gate),
    })
}

fn audit_display_severity(severity: Severity) -> AuditDisplaySeverity {
    match severity {
        Severity::Off => AuditDisplaySeverity::Off,
        Severity::Warn => AuditDisplaySeverity::Warn,
        Severity::Error => AuditDisplaySeverity::Error,
    }
}

fn audit_display_gate(gate: AuditGate) -> AuditDisplayGate {
    match gate {
        AuditGate::NewOnly => AuditDisplayGate::NewOnly,
        AuditGate::All => AuditDisplayGate::All,
    }
}

/// Print the TTY-only explain tip above the findings sections.
fn print_audit_explain_tip(show_headers: bool) {
    if show_headers && std::io::stdout().is_terminal() && !crate::report::sink::is_redirected() {
        outln!(
            "{}",
            "Tip: run `fallow explain <rule-code>`, for example `fallow explain unused-file`."
                .dimmed()
        );
        outln!();
    }
}

/// Emit a blank line followed by a section header when headers are enabled.
pub(super) fn print_audit_section_header(show_headers: bool, header: &str) {
    if show_headers {
        errln!();
        errln!("{header}");
    }
}

/// Abbreviate a 40-char hex SHA to 12 chars for display; leave anything else
/// (branch names, refspecs, the literal user typed for `--base`) untouched.
fn short_base_ref(base_ref: &str) -> &str {
    if base_ref.len() == 40 && base_ref.bytes().all(|b| b.is_ascii_hexdigit()) {
        &base_ref[..12]
    } else {
        base_ref
    }
}

/// Format the scope context line. When the base ref was auto-detected (or set
/// via `FALLOW_AUDIT_BASE`), append the provenance so the comparison target is
/// checkable, e.g. `vs a1b2c3d4e5f6 (merge-base with origin/main)`.
fn format_scope_line(result: &AuditResult) -> String {
    format_scope_line_parts(
        result.changed_files_count,
        &result.base_ref,
        result.base_description.as_deref(),
        result.base_sha.as_deref(),
    )
}

fn format_scope_line_parts(
    changed_files_count: usize,
    base_ref: &str,
    base_description: Option<&str>,
    base_sha: Option<&str>,
) -> String {
    let sha_suffix = base_sha.map_or(String::new(), |sha| format!(" ({sha}..HEAD)"));
    let base_display = match base_description {
        Some(description) => format!("{} ({description})", short_base_ref(base_ref)),
        None => base_ref.to_string(),
    };
    format!(
        "Audit scope: {} changed file{} vs {}{}",
        changed_files_count,
        plural(changed_files_count),
        base_display,
        sha_suffix
    )
}

/// Print a dimmed vital-signs line summarizing warn-only findings.
fn print_audit_vital_signs(result: &AuditResult) {
    let line = build_vital_sign_parts(&result.summary).join(" \u{00b7} ");
    outln!(
        "{} {} {}",
        "\u{25a0}".dimmed(),
        "Metrics:".dimmed(),
        line.dimmed()
    );
}

fn build_vital_sign_parts(summary: &AuditSummary) -> Vec<String> {
    let mut parts = Vec::new();
    // A skipped pass reports 0 findings, which must not read as a clean result.
    if summary.dead_code_skipped {
        parts.push("dead code skipped".to_string());
    } else {
        parts.push(format!("dead code {}", summary.dead_code_findings));
    }
    if summary.complexity_skipped {
        parts.push("complexity skipped".to_string());
    } else if let Some(max) = summary.max_cyclomatic {
        parts.push(format!(
            "complexity {} (warn, max cyclomatic: {max})",
            summary.complexity_findings
        ));
    } else {
        parts.push(format!("complexity {}", summary.complexity_findings));
    }
    if summary.duplication_skipped {
        parts.push("duplication skipped".to_string());
    } else {
        parts.push(format!("duplication {}", summary.duplication_clone_groups));
    }
    parts
}

/// Build summary parts for the status line (shared between warn and fail).
fn build_status_parts(
    summary: &AuditSummary,
    diff_risk: &fallow_output::DiffRiskReport,
) -> Vec<String> {
    let mut parts = Vec::new();
    if summary.dead_code_findings > 0 {
        let n = summary.dead_code_findings;
        parts.push(format!("dead code: {n} finding{}", plural(n)));
    }
    if summary.complexity_findings > 0 {
        let n = summary.complexity_findings;
        parts.push(format!("complexity: {n} finding{}", plural(n)));
    }
    if summary.duplication_clone_groups > 0 {
        let n = summary.duplication_clone_groups;
        parts.push(format!("duplication: {n} clone group{}", plural(n)));
    }
    let markers = summary.invalid_suppression_marker_findings;
    if markers > 0 {
        parts.push(format!("invalid suppression markers: {markers}"));
    }
    let thresholds = summary.invalid_threshold_override_findings;
    if thresholds > 0 {
        parts.push(format!("invalid threshold overrides: {thresholds}"));
    }
    if !diff_risk.is_empty() {
        let n = diff_risk.findings.len();
        parts.push(format!("diff risk: {n} finding{}", plural(n)));
    }
    parts
}

/// Print the final status line on stderr.
fn print_audit_status_line(result: &AuditResult) {
    let elapsed_str = format!("{:.2}s", result.elapsed.as_secs_f64());
    let n = result.changed_files_count;
    let files_str = format!("{n} changed file{}", plural(n));

    // The verdict judges findings only. A failed parse-error gate still exits
    // 1, so the line says so and never shows a check mark above it.
    let failed_parse_files = audit_parse_error_outcome(result)
        .filter(fallow_output::GateOutcome::fails_run)
        .map_or(0, |outcome| outcome.files.len());
    if failed_parse_files > 0 {
        let noun = if failed_parse_files == 1 {
            "file did"
        } else {
            "files did"
        };
        let findings = match result.verdict {
            AuditVerdict::Pass => format!("0 {} in {files_str}", pass_finding_noun(result)),
            AuditVerdict::Warn | AuditVerdict::Fail => format!(
                "{}{} \u{00b7} {files_str}",
                build_status_parts(&result.summary, &result.diff_risk).join(" \u{00b7} "),
                fail_on_findings_reason(result)
            ),
        };
        errln!(
            "{}",
            format!(
                "\u{2717} {findings}, parse-error gate failed: {failed_parse_files} {noun} not parse ({elapsed_str})"
            )
            .red()
            .bold()
        );
    } else {
        print_audit_verdict_line(result, &files_str, &elapsed_str);
    }
    print_audit_inherited_note(result);
    complexity_notes::print_estimated_crap_note(result);
}

/// The dimmed note about inherited findings that the audit gate left out.
fn print_audit_inherited_note(result: &AuditResult) {
    if !matches!(result.attribution.gate, AuditGate::All) {
        let worsened = result.attribution.complexity_worsened;
        let inherited = gate_excluded_inherited(result);
        if worsened > 0 {
            errln!(
                "  {}",
                format!(
                    "{worsened} inherited complexity finding{} got worse since {} ({})",
                    plural(worsened),
                    short_base_ref(&result.base_ref),
                    worsened_note_label(result),
                )
                .yellow()
            );
        }
        if inherited > 0 {
            errln!(
                "  {}",
                format!(
                    "audit gate excluded {inherited} inherited finding{} (run with --gate all to enforce)",
                    plural(inherited)
                )
                .dimmed()
            );
            print_audit_demotion_note(result);
        }
    }
    if result.performance {
        errln!(
            "  {}",
            format!("base_snapshot_skipped: {}", result.base_snapshot_skipped).dimmed()
        );
    }
}

/// Sub-line under the gate-excluded note naming how many of the inherited
/// clone groups were demoted from introduced, and which diff decided it
/// (issue #2220). Prints nothing when no demotion happened. Demoted keys are
/// counted as inherited, so the parent line is guaranteed to print whenever
/// this one does.
fn print_audit_demotion_note(result: &AuditResult) {
    let demoted = result.comparison.as_ref().map_or(0, |comparison| {
        if comparison.dupe_regions.regions().is_empty() {
            comparison.duplication.demoted_count()
        } else {
            comparison.dupe_regions.demoted_count()
        }
    });
    if demoted == 0 {
        return;
    }
    let source = result
        .dupe_demotion_diff_source
        .as_ref()
        .map_or_else(|| "unknown".to_string(), |s| s.label(&result.base_ref));
    let verb = if demoted == 1 { "was" } else { "were" };
    errln!(
        "    {}",
        format!(
            "of which {demoted} clone group{} {verb} reclassified as pre-existing: no duplicated line was added by this change (diff source: {source})",
            plural(demoted)
        )
        .dimmed()
    );
}

fn print_audit_json(result: &AuditResult, json_style: crate::json_style::JsonStyle) -> ExitCode {
    let output = match build_audit_json_output(result) {
        Ok(output) => output,
        Err(code) => return code,
    };
    report::emit_report_json(output, "audit", json_style)
}

pub(super) fn build_audit_json_output(result: &AuditResult) -> Result<serde_json::Value, ExitCode> {
    let mut check_results = result.check.as_ref().map(|check| check.results.clone());
    let mut health_report = result.health.as_ref().map(|health| health.report.clone());
    fallow_output::harmonize_dead_code_health_suppress_line_actions(
        check_results.as_mut(),
        health_report.as_mut(),
    );

    let dead_code = match (result.check.as_ref(), check_results.as_ref()) {
        (Some(check), Some(results)) => Some(build_audit_dead_code_json_with_results(
            result, check, results,
        )?),
        _ => None,
    };
    let duplication = result
        .duplication
        .as_ref()
        .map(|duplication| build_audit_duplication_json(result, duplication))
        .transpose()?;
    let complexity = match (result.health.as_ref(), health_report.as_ref()) {
        (Some(health), Some(report)) => {
            Some(build_audit_health_json_with_report(result, health, report)?)
        }
        _ => None,
    };

    fallow_output::audit_output::audit_render_model(
        AuditJsonOutputInput {
            gate_outcomes: audit_gate_outcomes(result),
            header: audit_json_header_input(result),
            meta: result
                .check
                .as_ref()
                .and_then(|check| check.type_aware_meta.clone())
                .map(|type_aware| fallow_types::envelope::Meta {
                    type_aware: Some(type_aware),
                    ..fallow_types::envelope::Meta::default()
                }),
            dead_code,
            duplication,
            complexity,
            diff_risk: result.diff_risk.clone(),
            cleared_complexity: super::cleared_complexity::report(result),
            workspace_changes: Some(result.workspace_changes.clone()),
            workspace_diagnostics: crate::report::notices::audit_root_diagnostics(result),
            next_steps: audit_next_steps(result),
            skipped: result.skipped.clone(),
        },
        crate::output_runtime::telemetry_analysis_run_id().as_deref(),
    )
    .map_err(|err| {
        emit_input_error(
            &format!("JSON serialization error: {err}"),
            OutputFormat::Json,
        )
    })
}

fn elapsed_ms_for_output(elapsed: std::time::Duration) -> u64 {
    u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX)
}

fn changed_files_count_for_output(changed_files_count: usize) -> u32 {
    u32::try_from(changed_files_count).unwrap_or(u32::MAX)
}

pub fn audit_json_header_input(result: &AuditResult) -> AuditJsonHeaderInput {
    AuditJsonHeaderInput {
        schema_version: SchemaVersion(AUDIT_SCHEMA_VERSION),
        version: ToolVersion(env!("CARGO_PKG_VERSION").to_string()),
        verdict: result.verdict,
        changed_files_count: changed_files_count_for_output(result.changed_files_count),
        base_ref: result.base_ref.clone(),
        base_description: result.base_description.clone(),
        head_sha: result.head_sha.clone(),
        elapsed_ms: ElapsedMs(elapsed_ms_for_output(result.elapsed)),
        base_snapshot_skipped: result.performance.then_some(result.base_snapshot_skipped),
        summary: result.summary.clone(),
        attribution: result.attribution.clone(),
    }
}

pub fn insert_audit_dead_code_json(
    obj: &mut serde_json::Map<String, serde_json::Value>,
    result: &AuditResult,
    check: &crate::check::CheckResult,
) -> Result<(), ExitCode> {
    let json = build_audit_dead_code_json(result, check)?;
    obj.insert("dead_code".into(), json);
    Ok(())
}

fn build_audit_dead_code_json(
    result: &AuditResult,
    check: &crate::check::CheckResult,
) -> Result<serde_json::Value, ExitCode> {
    build_audit_dead_code_json_with_results(result, check, &check.results)
}

fn build_audit_dead_code_json_with_results(
    result: &AuditResult,
    check: &crate::check::CheckResult,
    results: &AnalysisResults,
) -> Result<serde_json::Value, ExitCode> {
    match report::api_check_json_payload_with_config_fixable(
        results,
        &check.config.root,
        check.elapsed,
        check.flags.contains(CheckResultFlags::CONFIG_FIXABLE),
        &check.workspace_diagnostics,
        fallow_output::json_output::CheckJsonExtraOutputs {
            production: check.config.production(),
            baseline_staleness: check
                .baseline_staleness
                .as_ref()
                .map(|loaded| loaded.to_envelope(0)),
            ..Default::default()
        },
    ) {
        Ok(mut json) => {
            if let Some(ref base) = result.base_snapshot {
                if result.comparison.is_some() {
                    annotate_stale_suppressions_json(
                        &mut json,
                        results,
                        &check.config.root,
                        &base.dead_code,
                    );
                } else {
                    annotate_dead_code_json(
                        &mut json,
                        results,
                        &check.config.root,
                        &base.dead_code,
                    );
                }
            }
            Ok(json)
        }
        Err(e) => Err(emit_input_error(
            &format!("JSON serialization error: {e}"),
            OutputFormat::Json,
        )),
    }
}

pub fn insert_audit_duplication_json(
    obj: &mut serde_json::Map<String, serde_json::Value>,
    result: &AuditResult,
    duplication: &DuplicationResult,
) -> Result<(), ExitCode> {
    let json = build_audit_duplication_json(result, duplication)?;
    obj.insert("duplication".into(), json);
    Ok(())
}

fn build_audit_duplication_json(
    result: &AuditResult,
    duplication: &DuplicationResult,
) -> Result<serde_json::Value, ExitCode> {
    let mut payload =
        DuplicationReportPayload::<EngineCloneMetadata>::from_report(&duplication.report);
    for finding in &mut payload.clone_groups {
        finding.effective_severity =
            audit_run::clone_group_effective_severity(&duplication.config, &finding.group);
    }
    match serde_json::to_value(&payload) {
        Ok(mut json) => {
            let root_prefix = format!("{}/", duplication.config.root.display());
            report::strip_root_prefix(&mut json, &root_prefix);
            insert_duplication_baseline_staleness(&mut json, duplication);
            if let Some(ref base) = result.base_snapshot {
                if let Some(comparison) = result.comparison.as_ref() {
                    let clones = &comparison.duplication;
                    annotate_domain_json(&mut json, "clone_groups", clones.introduced());
                    annotate_domain_demotions_json(
                        &mut json,
                        "clone_groups",
                        clones.demoted(),
                        fallow_output::duplication_output::CloneDemotionReason::NoAddedLines,
                    );
                    comparison.dupe_regions.annotate_json(&mut json);
                } else {
                    annotate_duplication_json(
                        &mut json,
                        &duplication.report,
                        &duplication.config.root,
                        &base.duplication,
                    );
                }
            }
            Ok(json)
        }
        Err(e) => Err(emit_input_error(
            &format!("JSON serialization error: {e}"),
            OutputFormat::Json,
        )),
    }
}

/// Publish the duplication sub-pass's view of its loaded baseline at the audit
/// `duplication` section root, where the standalone `duplication` envelope carries
/// the same key.
///
/// Inserted into the serialized value rather than added to
/// `DuplicationReportPayload`, because that payload is `serde(flatten)`ed into
/// `DuplicationOutput`, which owns a `baseline_staleness` of its own: a typed member
/// would put two keys of that name at the standalone envelope root. The audit
/// section is built from the payload alone and never flows through the
/// envelope, so this is the only carrier it has.
fn insert_duplication_baseline_staleness(
    json: &mut serde_json::Value,
    duplication: &DuplicationResult,
) {
    let Some(loaded) = duplication.baseline_staleness.as_ref() else {
        return;
    };
    let Some(object) = json.as_object_mut() else {
        return;
    };
    if let Ok(staleness) = serde_json::to_value(loaded.to_envelope(0)) {
        object.insert("baseline_staleness".into(), staleness);
    }
}

pub fn insert_audit_health_json(
    obj: &mut serde_json::Map<String, serde_json::Value>,
    result: &AuditResult,
    health: &crate::health::HealthResult,
) -> Result<(), ExitCode> {
    let json = build_audit_health_json(result, health)?;
    obj.insert("complexity".into(), json);
    Ok(())
}

fn build_audit_health_json(
    result: &AuditResult,
    health: &crate::health::HealthResult,
) -> Result<serde_json::Value, ExitCode> {
    build_audit_health_json_with_report(result, health, &health.report)
}

fn build_audit_health_json_with_report(
    result: &AuditResult,
    health: &crate::health::HealthResult,
    report: &fallow_output::HealthReport,
) -> Result<serde_json::Value, ExitCode> {
    match serde_json::to_value(report) {
        Ok(mut json) => {
            let root_prefix = format!("{}/", health.config.root.display());
            report::strip_root_prefix(&mut json, &root_prefix);
            if let Some(ref base) = result.base_snapshot {
                let mut base_health = audit_keys::complexity_baseline_keys(&base.health);
                base_health.extend(base.styling.iter().cloned());
                annotate_health_json(&mut json, report, &health.config.root, &base_health);
            }
            Ok(json)
        }
        Err(e) => Err(emit_input_error(
            &format!("JSON serialization error: {e}"),
            OutputFormat::Json,
        )),
    }
}

fn audit_next_steps(result: &AuditResult) -> Vec<fallow_types::output::NextStep> {
    let input = fallow_output::build_audit_next_steps_input(
        result
            .check
            .as_ref()
            .map(|check| (&check.results, check.config.root.as_path())),
        result.health.as_ref().map(|health| &health.report),
        crate::report::suggestions::suggestions_enabled(),
    );
    fallow_output::build_audit_next_steps(&input)
}

/// The grade of each audit clone group, for the SARIF and CodeClimate levels.
/// It reads the same JSON fields as `fallow report --from` reads from a saved
/// audit, so both give the same levels.
fn audit_clone_sarif_grades(
    result: &AuditResult,
    duplication: &DuplicationResult,
) -> Vec<fallow_output::CloneGroupSarifGrade> {
    let Ok(duplication) = build_audit_duplication_json(result, duplication) else {
        return Vec::new();
    };
    fallow_output::audit_clone_sarif_grades(
        &duplication,
        matches!(result.attribution.gate, AuditGate::NewOnly),
    )
}

fn build_audit_sarif_output(result: &AuditResult) -> serde_json::Value {
    let check_sarif = result.check.as_ref().map(|check| {
        let mut sarif =
            report::api_sarif_document(&check.results, &check.config.root, &check.config.rules);
        report::sarif::annotate_type_aware_sarif(&mut sarif, check.type_aware_meta.as_ref());
        report::sarif::annotate_config_pattern_sarif(&mut sarif, &check.workspace_diagnostics);
        sarif
    });
    let health_sarif = result
        .health
        .as_ref()
        .map(|health| report::api_health_sarif_document(&health.report, &health.config.root));
    let clone_grades = result
        .duplication
        .as_ref()
        .map_or_default(|duplication| audit_clone_sarif_grades(result, duplication));
    let selected_runs = if result.shallow_clone_without_base {
        AuditSarifSelectedRuns::default()
    } else {
        AuditSarifSelectedRuns::from_summary(&result.summary)
    };
    fallow_output::audit_output::build_audit_sarif(AuditSarifOutputInput {
        dead_code: check_sarif.as_ref(),
        duplication: result.duplication.as_ref().map(|duplication| {
            fallow_output::DuplicationSarifInput {
                audit: Some(&clone_grades),
                ..report::api_duplication_sarif_input(&duplication.report, &duplication.config.root)
            }
        }),
        health: health_sarif.as_ref(),
        diff_risk: Some(&result.diff_risk),
        selected_runs,
    })
}

fn print_audit_sarif(result: &AuditResult) -> ExitCode {
    let combined = build_audit_sarif_output(result);
    report::emit_json(&combined, "SARIF audit")
}

#[cfg(test)]
mod tests {
    use std::process::ExitCode;

    use fallow_config::{AuditGate, OutputFormat};
    use fallow_output::PrDecisionConclusion;

    use crate::audit::test_fixture::{audit_result, empty_summary};
    use crate::audit::{AuditAttribution, AuditResult, AuditSummary, AuditVerdict};
    use crate::exit_codes::{exit_gate_failed, exit_invalid_input};

    use super::{
        audit_decision_conclusion, build_audit_codeclimate, build_audit_json_output,
        build_audit_sarif_output, build_status_parts, build_vital_sign_parts, diff_risk_lines,
        format_scope_line_parts, print_audit_result, short_base_ref,
        styling_finding_audit_context_label,
    };

    #[test]
    fn short_base_ref_abbreviates_full_sha() {
        assert_eq!(
            short_base_ref("611d151e8250146426ff3178e94207f8a8d3cc7b"),
            "611d151e8250"
        );
    }

    #[test]
    fn short_base_ref_leaves_branch_names_and_refspecs_untouched() {
        assert_eq!(short_base_ref("main"), "main");
        assert_eq!(short_base_ref("origin/main"), "origin/main");
        assert_eq!(short_base_ref("HEAD~5"), "HEAD~5");
        // Not 40 chars, so not treated as a SHA.
        assert_eq!(short_base_ref("611d151e8250"), "611d151e8250");
        // 40 chars but contains a non-hex character: left untouched.
        assert_eq!(
            short_base_ref("611d151e8250146426ff3178e94207f8a8d3ccZZ"),
            "611d151e8250146426ff3178e94207f8a8d3ccZZ"
        );
    }

    #[test]
    fn format_scope_line_parts_uses_plural_ref_provenance_and_base_sha() {
        assert_eq!(
            format_scope_line_parts(
                1,
                "611d151e8250146426ff3178e94207f8a8d3cc7b",
                Some("merge-base with origin/main"),
                Some("BASESHA")
            ),
            "Audit scope: 1 changed file vs 611d151e8250 (merge-base with origin/main) (BASESHA..HEAD)"
        );
        assert_eq!(
            format_scope_line_parts(3, "origin/main", None, None),
            "Audit scope: 3 changed files vs origin/main"
        );
    }

    #[test]
    fn styling_finding_audit_context_label_explains_gate_state() {
        assert_eq!(
            styling_finding_audit_context_label(
                fallow_config::Severity::Error,
                "rules.css-selector-complexity",
                Some("introduced design-system drift since HEAD"),
                AuditGate::NewOnly,
            ),
            "(gated: rules.css-selector-complexity=error, introduced design-system drift since HEAD)"
        );
        assert_eq!(
            styling_finding_audit_context_label(
                fallow_config::Severity::Error,
                "rules.css-selector-complexity",
                Some("inherited styling debt from HEAD"),
                AuditGate::NewOnly,
            ),
            "(not gated: rules.css-selector-complexity=error, inherited styling debt from HEAD)"
        );
        assert_eq!(
            styling_finding_audit_context_label(
                fallow_config::Severity::Warn,
                "rules.css-selector-complexity",
                None,
                AuditGate::All,
            ),
            "(advisory: rules.css-selector-complexity=warn)"
        );
    }

    #[test]
    fn build_status_parts_describes_only_non_empty_categories() {
        let summary = AuditSummary {
            dead_code_findings: 1,
            dead_code_has_errors: true,
            complexity_findings: 2,
            max_cyclomatic: Some(12),
            duplication_clone_groups: 3,
            invalid_suppression_marker_findings: 2,
            invalid_threshold_override_findings: 1,
            ..empty_summary()
        };

        let no_diff_risk = fallow_output::DiffRiskReport::default();
        assert_eq!(
            build_status_parts(&summary, &no_diff_risk),
            vec![
                "dead code: 1 finding".to_string(),
                "complexity: 2 findings".to_string(),
                "duplication: 3 clone groups".to_string(),
                "invalid suppression markers: 2".to_string(),
                "invalid threshold overrides: 1".to_string(),
            ]
        );

        let empty = empty_summary();
        assert!(build_status_parts(&empty, &no_diff_risk).is_empty());
    }

    #[test]
    fn build_status_parts_names_diff_risk_when_it_is_the_only_signal() {
        let empty = empty_summary();
        let finding = fallow_output::DiffRiskFinding {
            rule: fallow_output::DiffRiskRule::AddedSuppression,
            kind: None,
            path: "src/b.ts".to_owned(),
            line: Some(2),
            message: "m".to_owned(),
            evidence: "@ts-ignore".to_owned(),
            severity: fallow_output::DiffRiskSeverity::Warn,
            introduced: true,
            related: Vec::new(),
            actions: Vec::new(),
            suppression: None,
        };
        let one = fallow_output::DiffRiskReport::from(vec![finding.clone()]);
        assert_eq!(
            build_status_parts(&empty, &one),
            vec!["diff risk: 1 finding".to_string()]
        );
        let two = fallow_output::DiffRiskReport::from(vec![finding.clone(), finding]);
        assert_eq!(
            build_status_parts(&empty, &two),
            vec!["diff risk: 2 findings".to_string()]
        );
    }

    #[test]
    fn build_vital_sign_parts_includes_warn_threshold_when_present() {
        let summary = AuditSummary {
            dead_code_findings: 0,
            dead_code_has_errors: false,
            complexity_findings: 2,
            max_cyclomatic: Some(18),
            duplication_clone_groups: 1,
            ..empty_summary()
        };

        assert_eq!(
            build_vital_sign_parts(&summary),
            vec![
                "dead code 0".to_string(),
                "complexity 2 (warn, max cyclomatic: 18)".to_string(),
                "duplication 1".to_string(),
            ]
        );
    }

    #[test]
    fn build_vital_sign_parts_omits_threshold_when_absent() {
        let summary = AuditSummary {
            dead_code_findings: 3,
            dead_code_has_errors: false,
            complexity_findings: 0,
            max_cyclomatic: None,
            duplication_clone_groups: 0,
            ..empty_summary()
        };

        assert_eq!(
            build_vital_sign_parts(&summary),
            vec![
                "dead code 3".to_string(),
                "complexity 0".to_string(),
                "duplication 0".to_string(),
            ]
        );
    }

    #[test]
    fn build_vital_sign_parts_marks_skipped_sub_analyses() {
        let summary = |dead_code_skipped, complexity_skipped, duplication_skipped| AuditSummary {
            dead_code_findings: 0,
            dead_code_has_errors: false,
            dead_code_skipped,
            complexity_skipped,
            duplication_skipped,
            complexity_findings: 1,
            max_cyclomatic: None,
            duplication_clone_groups: 0,
            ..empty_summary()
        };

        assert_eq!(
            build_vital_sign_parts(&summary(true, false, false)),
            vec![
                "dead code skipped".to_string(),
                "complexity 1".to_string(),
                "duplication 0".to_string(),
            ]
        );
        assert_eq!(
            build_vital_sign_parts(&summary(false, true, true)),
            vec![
                "dead code 0".to_string(),
                "complexity skipped".to_string(),
                "duplication skipped".to_string(),
            ]
        );
    }

    #[test]
    fn build_audit_codeclimate_returns_empty_finding_list_without_findings() {
        let result = audit_result(AuditVerdict::Pass, OutputFormat::CodeClimate);

        assert_eq!(build_audit_codeclimate(&result), serde_json::json!([]));
    }

    #[test]
    fn print_audit_result_rejects_badge_format() {
        let result = audit_result(AuditVerdict::Pass, OutputFormat::Badge);

        assert_eq!(
            print_audit_result(&result, true, false),
            exit_invalid_input()
        );
    }

    #[test]
    fn audit_verdict_maps_to_pr_decision_conclusion() {
        assert_eq!(
            audit_decision_conclusion(AuditVerdict::Pass),
            PrDecisionConclusion::Success
        );
        assert_eq!(
            audit_decision_conclusion(AuditVerdict::Warn),
            PrDecisionConclusion::Neutral
        );
        assert_eq!(
            audit_decision_conclusion(AuditVerdict::Fail),
            PrDecisionConclusion::Failure
        );
    }

    fn audit_result_with_findings(verdict: AuditVerdict, output: OutputFormat) -> AuditResult {
        let mut result = audit_result(verdict, output);
        result.summary = AuditSummary {
            dead_code_findings: 2,
            dead_code_has_errors: true,
            complexity_findings: 1,
            max_cyclomatic: Some(14),
            duplication_clone_groups: 3,
            ..empty_summary()
        };
        result.changed_files_count = 4;
        result
    }

    #[test]
    fn print_audit_json_emits_optional_header_fields() {
        let mut result = audit_result(AuditVerdict::Pass, OutputFormat::Json);
        result.base_description = Some("merge-base with origin/main".to_string());
        result.head_sha = Some("abc123".to_string());
        result.performance = true;
        result.base_snapshot_skipped = true;
        result.changed_files_count = 5;

        // Pass verdict + successful JSON emit (no sub-results) maps to success;
        // Exercises the typed audit header's optional base_description /
        // head_sha / performance branches and the empty next-steps path.
        assert_eq!(print_audit_result(&result, true, false), ExitCode::SUCCESS);
    }

    #[test]
    fn build_audit_json_output_uses_typed_audit_contract() {
        let mut result = audit_result(AuditVerdict::Pass, OutputFormat::Json);
        result.base_description = Some("merge-base with origin/main".to_string());
        result.head_sha = Some("abc123".to_string());
        result.performance = true;
        result.base_snapshot_skipped = true;
        result.changed_files_count = 5;

        let json = build_audit_json_output(&result).expect("audit JSON should build");

        assert_eq!(json["kind"], "audit");
        assert_eq!(json["command"], "audit");
        assert_eq!(json["base_description"], "merge-base with origin/main");
        assert_eq!(json["head_sha"], "abc123");
        assert_eq!(json["base_snapshot_skipped"], true);
        assert_eq!(json["changed_files_count"], 5);
    }

    #[test]
    fn print_audit_result_renders_sarif_skeleton_without_findings() {
        let mut result = audit_result(AuditVerdict::Pass, OutputFormat::Sarif);
        let sarif = build_audit_sarif_output(&result);
        assert_eq!(sarif["version"], "2.1.0");
        assert_eq!(sarif["runs"].as_array().expect("runs").len(), 3);
        assert_eq!(print_audit_result(&result, true, false), ExitCode::SUCCESS);

        result.shallow_clone_without_base = true;
        let skipped = build_audit_sarif_output(&result);
        assert!(skipped["runs"].as_array().expect("runs").is_empty());
    }

    #[test]
    fn print_audit_result_renders_codeclimate_without_findings() {
        let result = audit_result(AuditVerdict::Pass, OutputFormat::CodeClimate);

        assert_eq!(print_audit_result(&result, true, false), ExitCode::SUCCESS);
    }

    #[test]
    fn print_audit_result_renders_pr_comment_for_both_providers() {
        for format in [OutputFormat::PrCommentGithub, OutputFormat::PrCommentGitlab] {
            let result = audit_result(AuditVerdict::Pass, format);
            assert_eq!(print_audit_result(&result, true, false), ExitCode::SUCCESS);
        }
    }

    #[test]
    fn print_audit_result_renders_review_envelope_for_both_providers() {
        for format in [OutputFormat::ReviewGithub, OutputFormat::ReviewGitlab] {
            let result = audit_result(AuditVerdict::Pass, format);
            assert_eq!(print_audit_result(&result, true, false), ExitCode::SUCCESS);
        }
    }

    #[test]
    fn print_audit_result_compact_and_markdown_use_human_path() {
        for format in [OutputFormat::Compact, OutputFormat::Markdown] {
            let result = audit_result(AuditVerdict::Pass, format);
            assert_eq!(print_audit_result(&result, true, false), ExitCode::SUCCESS);
        }
    }

    #[test]
    fn print_audit_result_human_pass_renders_scope_and_status_line() {
        let mut result = audit_result(AuditVerdict::Pass, OutputFormat::Human);
        result.changed_files_count = 2;

        // quiet=false drives the scope line + the green "no findings" status line.
        assert_eq!(print_audit_result(&result, false, false), ExitCode::SUCCESS);
    }

    #[test]
    fn print_audit_result_human_warn_renders_vital_signs_and_notes() {
        let mut result = audit_result_with_findings(AuditVerdict::Warn, OutputFormat::Human);
        result.attribution = AuditAttribution {
            gate: AuditGate::NewOnly,
            dead_code_inherited: 2,
            complexity_inherited: 1,
            duplication_inherited: 0,
            ..AuditAttribution::default()
        };
        result.performance = true;

        // Warn + findings (without sub-results) covers the explain tip, vital
        // signs, the gate-excluded inherited note, and the performance note.
        assert_eq!(print_audit_result(&result, false, false), ExitCode::SUCCESS);
    }

    #[test]
    fn print_audit_result_human_fail_renders_red_status_line() {
        let result = audit_result_with_findings(AuditVerdict::Fail, OutputFormat::Human);

        // Fail maps to exit 1 and renders the red status line via build_status_parts.
        assert_eq!(
            print_audit_result(&result, false, false),
            exit_gate_failed()
        );
    }

    #[test]
    fn diff_risk_lines_show_location_rule_kind_and_evidence() {
        let report = fallow_output::DiffRiskReport {
            findings: vec![
                fallow_output::DiffRiskFinding {
                    rule: fallow_output::DiffRiskRule::WeakenedTest,
                    kind: Some(fallow_output::WeakenedTestKind::SkipOnly),
                    path: "src/a.test.ts".to_owned(),
                    line: Some(4),
                    message: "m".to_owned(),
                    evidence: "it.skip".to_owned(),
                    severity: fallow_output::DiffRiskSeverity::Warn,
                    introduced: true,
                    related: Vec::new(),
                    actions: Vec::new(),
                    suppression: None,
                },
                fallow_output::DiffRiskFinding {
                    rule: fallow_output::DiffRiskRule::AddedSuppression,
                    kind: None,
                    path: "src/b.ts".to_owned(),
                    line: None,
                    message: "m".to_owned(),
                    evidence: "@ts-ignore".to_owned(),
                    severity: fallow_output::DiffRiskSeverity::Error,
                    introduced: true,
                    related: Vec::new(),
                    actions: Vec::new(),
                    suppression: None,
                },
            ],
            ..Default::default()
        };
        assert_eq!(
            diff_risk_lines(&report),
            vec![
                "  src/a.test.ts:4  weakened-test (skip-only) [warn]  it.skip".to_owned(),
                "  src/b.ts  added-suppression [error]  @ts-ignore".to_owned(),
            ]
        );
    }
}
