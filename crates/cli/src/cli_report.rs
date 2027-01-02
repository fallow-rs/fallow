//! `fallow report --from <results.json>`: render an EXISTING fallow JSON
//! envelope in another format without re-running analysis (the analyze-once
//! flow: `fallow --format json -o results.json`, then one `report` call per
//! rendered surface).
//!
//! Supports GitHub-native text, CodeClimate, SARIF, markdown, and GitHub/GitLab
//! PR feedback formats. Dispatch is on the envelope's `kind` field, so any envelope
//! produced by `--format json`
//! (dead-code, architecture, duplication, health, audit, security, or the bare
//! combined run)
//! renders byte-identically to the direct `--format` run, with one exception:
//! the live PR comment of a combined run has its own layout, and this command
//! renders the per-finding layout for it.
//!
//! `--mutation-report` and `--mutation-not-run` join the mutation evidence of
//! the CI job to the render. Only this command has that join, so a render
//! with one of these flags has no live equivalent. The join merges the
//! `mutation-min-score` and `mutation-min-coverage` gates into the envelope
//! first, so the status note and the gate rows name them. Then the survivor
//! findings follow the analysis findings, after the shared diff filter. SARIF
//! gets a separate run with every survivor, without the diff filter.

#[path = "cli_report_scope.rs"]
mod scope;
pub use scope::scope_saved;

use std::path::Path;
use std::process::ExitCode;

use fallow_config::OutputFormat;
use fallow_engine::project_config::load_config_file;
use fallow_output::{GroupByMode, PrDecisionConclusion};
use serde::Deserialize;

use crate::cli_args::MutationNotRunArg;
use crate::exit_codes::{EXIT_OK, INVALID_INPUT};
use crate::report::ci::pr_comment::{MutationSurface, Provider};
use crate::report::github_annotations::{self, EnvelopeKind};
use crate::report::github_summary;
use crate::report::mutation_evidence::MutationEvidence;
use crate::runtime_support::ConfigFlags;
use crate::telemetry;

/// The mutation evidence that one `fallow report` call joins to the render.
#[derive(Clone, Copy, Debug)]
pub enum MutationInput<'a> {
    /// `--mutation-report <PATH>`: a saved mutation report, or the error
    /// envelope of a failed `fallow mutation` run.
    Report(&'a Path),
    /// `--mutation-not-run <REASON>`: why the CI job did not run mutation
    /// testing.
    NotRun(MutationNotRunArg),
}

/// The mutation flags of one `fallow report` call.
#[derive(Clone, Copy, Debug)]
pub struct MutationRequest<'a> {
    /// The evidence to join.
    pub input: MutationInput<'a>,
    /// The `--root` as the user wrote it, for the inspect command of the
    /// mutation section. `None` when the call has no `--root`.
    pub root_flag: Option<&'a Path>,
}

/// The refusal of the mutation flags with a format that cannot show them.
const MUTATION_FORMATS_ONLY: &str = "--mutation-report and --mutation-not-run apply to the pr-comment, review, github-summary, github-annotations, codeclimate and sarif formats only";

/// The refusal of the mutation flags with a saved `fallow fix` envelope.
const MUTATION_NOT_FOR_FIX: &str =
    "--mutation-report and --mutation-not-run do not apply to a saved fallow fix envelope";

/// Run `fallow report --from <file>` with the global `--format` and `--root`.
/// `quiet` removes the stderr notes, as on the live run of the same format.
pub fn run_report(
    from: &Path,
    output: OutputFormat,
    root: &Path,
    report_config: ConfigFlags<'_>,
    quiet: bool,
    mutation: Option<MutationRequest<'_>>,
) -> ExitCode {
    if let Some(path) = report_config.path
        && let Err(error) = load_config_file(root, Some(path), report_config.file_options())
    {
        return invalid_report_input(
            &format!(
                "failed to load report config {}: {}",
                path.display(),
                error.message()
            ),
            output,
            telemetry::FailureReason::Validation,
        );
    }
    let Some(target) = report_target(output) else {
        return invalid_report_input(
            "fallow report supports --format github-annotations, github-summary, codeclimate, sarif, markdown, pr-comment-github, pr-comment-gitlab, review-github, review-gitlab, or json with --changed-files",
            output,
            telemetry::FailureReason::UnsupportedFormat,
        );
    };
    if mutation.is_some()
        && let Err(error) = validate_mutation_target(target)
    {
        return invalid_report_input(error, output, telemetry::FailureReason::UnsupportedFormat);
    }
    let envelope = match load_envelope(from, output) {
        Ok(envelope) => envelope,
        Err(code) => return code,
    };
    if let Err(code) = validate_shared_state_report(&envelope, target, output) {
        return code;
    }
    let mut saved = match prepare_saved_envelope(envelope, output) {
        Ok(saved) => saved,
        Err(code) => return code,
    };
    let kind = match envelope_kind(&saved.envelope, from, output) {
        Ok(kind) => kind,
        Err(code) => return code,
    };
    if mutation.is_some()
        && let Err(error) = validate_mutation_kind(kind)
    {
        return invalid_report_input(error, output, telemetry::FailureReason::UnsupportedFormat);
    }
    if let Err(error) = validate_report_target(target, kind) {
        return invalid_report_input(&error, output, telemetry::FailureReason::UnsupportedFormat);
    }
    if let Err(error) = validate_saved_report_envelope(kind, &saved.envelope).and_then(|()| {
        prepare_audit_brief_gate_outcomes(kind, &mut saved.envelope, saved.exit_code)
    }) {
        return invalid_report_input(&error, output, telemetry::FailureReason::Validation);
    }
    let mut evidence = match mutation
        .map(|request| join_mutation_evidence(request, root, &mut saved.envelope, output))
        .transpose()
    {
        Ok(evidence) => evidence,
        Err(code) => return code,
    };
    let survivors = inline_survivors(evidence.as_mut(), target);
    let mutation = evidence.as_ref().map(|evidence| MutationSurface {
        view: evidence.view(),
        survivors: &survivors,
    });
    let resolver = match saved_group_resolver(kind, saved.grouped_by, root, report_config, output) {
        Ok(resolver) => resolver,
        Err(code) => return code,
    };
    if !quiet && target.renders_severity() {
        crate::report::sarif::note_saved_severity_fallback(
            kind,
            &saved.envelope,
            root,
            report_config,
        );
    }
    crate::report::config_pattern_text::print_stderr_notes(
        &crate::report::config_pattern_text::envelope_diagnostics(&saved.envelope),
        output,
        quiet,
    );
    print_saved_target(
        target,
        kind,
        &SavedRender {
            envelope: &saved.envelope,
            root,
            report_config,
            resolver: resolver.as_ref(),
            output,
            quiet,
            exit_code: saved.exit_code,
            evidence: evidence.as_ref(),
        },
        mutation,
    )
}

/// The survivor findings of the inline surfaces. They set the inline overflow
/// of the view, so call this before a surface reads the view. SARIF reads the
/// evidence itself and gets none.
fn inline_survivors(
    evidence: Option<&mut MutationEvidence>,
    target: ReportTarget,
) -> Vec<fallow_output::CodeClimateFinding> {
    evidence
        .filter(|_| !matches!(target, ReportTarget::Sarif))
        .map_or_default(MutationEvidence::codeclimate_findings)
}

/// The parsed input of one saved render, shared by every target.
struct SavedRender<'a> {
    envelope: &'a serde_json::Value,
    root: &'a Path,
    report_config: ConfigFlags<'a>,
    resolver: Option<&'a crate::report::OwnershipResolver>,
    output: OutputFormat,
    quiet: bool,
    exit_code: Option<u8>,
    /// The mutation evidence before the diff filter and the inline cap.
    evidence: Option<&'a MutationEvidence>,
}

/// Print the saved envelope in the format of `target`, with the mutation
/// evidence when the call has a mutation flag.
fn print_saved_target(
    target: ReportTarget,
    kind: EnvelopeKind,
    saved: &SavedRender<'_>,
    mutation: Option<MutationSurface<'_>>,
) -> ExitCode {
    let SavedRender {
        envelope,
        root,
        report_config,
        resolver,
        output,
        quiet,
        exit_code,
        evidence,
    } = *saved;
    match target {
        ReportTarget::GithubAnnotations => {
            github_annotations::print_annotations_with_mutation(kind, envelope, root, mutation)
        }
        ReportTarget::GithubSummary => github_summary::print_summary_with_mutation(
            kind,
            envelope,
            root,
            mutation.map(|mutation| mutation.view),
        ),
        ReportTarget::Markdown => render_saved_markdown(kind, envelope, root, resolver, output),
        ReportTarget::CodeClimate => {
            crate::report::codeclimate::print_envelope_codeclimate_with_config(
                kind,
                envelope,
                root,
                report_config,
                resolver,
                mutation.map_or(&[], |mutation| mutation.survivors),
            )
        }
        ReportTarget::Sarif => crate::report::sarif::print_envelope_sarif_with_config(
            kind,
            envelope,
            root,
            report_config,
            resolver,
            quiet,
            evidence,
        ),
        ReportTarget::PrComment(provider) | ReportTarget::Review(provider) => {
            render_saved_ci_target(
                target,
                provider,
                kind,
                envelope,
                root,
                report_config,
                resolver,
                output,
                mutation,
                exit_code.unwrap_or(EXIT_OK),
            )
        }
    }
}

/// Read the mutation evidence of `request` and merge its gate into
/// `envelope`, so the status note and the gate rows name it. An input error
/// exits 2 with `FALLOW_MUTATION_REPORT_INVALID`.
fn join_mutation_evidence(
    request: MutationRequest<'_>,
    root: &Path,
    envelope: &mut serde_json::Value,
    output: OutputFormat,
) -> Result<MutationEvidence, ExitCode> {
    let evidence = load_mutation_evidence(request, root).map_err(|mut error| {
        crate::run_facts::observe(|facts| {
            facts.note_failure_reason(telemetry::FailureReason::Validation);
        });
        // `report` has no JSON format, so the human error line is the only
        // place that can name the code, as the unreadable-report warning does.
        if let Some(code) = &error.code {
            error.message = format!("{code}: {}", error.message);
        }
        crate::error::emit_programmatic_error(&error, output, crate::error::requested_json_style())
    })?;
    evidence.merge_gate_outcomes(envelope);
    Ok(evidence)
}

/// Read the mutation evidence of `request`. `root` is the resolved `--root`,
/// which must be the root of the mutation run.
fn load_mutation_evidence(
    request: MutationRequest<'_>,
    root: &Path,
) -> Result<MutationEvidence, fallow_output::ProgrammaticError> {
    let evidence = match request.input {
        MutationInput::Report(path) => MutationEvidence::load(path, root)?,
        MutationInput::NotRun(reason) => MutationEvidence::not_run(reason),
    };
    Ok(evidence.with_root_flag(request.root_flag))
}

/// Refuse the mutation flags for a format that has no mutation surface.
const fn validate_mutation_target(target: ReportTarget) -> Result<(), &'static str> {
    match target {
        ReportTarget::Markdown => Err(MUTATION_FORMATS_ONLY),
        ReportTarget::GithubAnnotations
        | ReportTarget::GithubSummary
        | ReportTarget::CodeClimate
        | ReportTarget::Sarif
        | ReportTarget::PrComment(_)
        | ReportTarget::Review(_) => Ok(()),
    }
}

/// Refuse the mutation flags for a saved `fallow fix` envelope, which has no
/// findings to join them to.
const fn validate_mutation_kind(kind: EnvelopeKind) -> Result<(), &'static str> {
    if matches!(kind, EnvelopeKind::Fix) {
        return Err(MUTATION_NOT_FOR_FIX);
    }
    Ok(())
}

/// Emit an invalid-input error of `fallow report` and note the failure reason.
fn invalid_report_input(
    message: &str,
    output: OutputFormat,
    reason: telemetry::FailureReason,
) -> ExitCode {
    crate::emit_known_failure(message, INVALID_INPUT, output, reason)
}

/// Print the markdown document of a saved envelope, or exit 2 with the reason
/// when the envelope has no saved markdown document.
fn render_saved_markdown(
    kind: EnvelopeKind,
    envelope: &serde_json::Value,
    root: &Path,
    resolver: Option<&crate::report::OwnershipResolver>,
    output: OutputFormat,
) -> ExitCode {
    match crate::report::print_saved_markdown(kind, envelope, root, resolver) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => crate::emit_known_failure(
            &error,
            INVALID_INPUT,
            output,
            telemetry::FailureReason::Validation,
        ),
    }
}

/// The saved-render target of a `--format`, or `None` when `report` does not
/// support that format.
const fn report_target(output: OutputFormat) -> Option<ReportTarget> {
    match output {
        OutputFormat::GithubAnnotations => Some(ReportTarget::GithubAnnotations),
        OutputFormat::GithubSummary => Some(ReportTarget::GithubSummary),
        OutputFormat::CodeClimate => Some(ReportTarget::CodeClimate),
        OutputFormat::Sarif => Some(ReportTarget::Sarif),
        OutputFormat::Markdown => Some(ReportTarget::Markdown),
        OutputFormat::PrCommentGithub => Some(ReportTarget::PrComment(Provider::Github)),
        OutputFormat::PrCommentGitlab => Some(ReportTarget::PrComment(Provider::Gitlab)),
        OutputFormat::ReviewGithub => Some(ReportTarget::Review(Provider::Github)),
        OutputFormat::ReviewGitlab => Some(ReportTarget::Review(Provider::Gitlab)),
        _ => None,
    }
}

fn validate_report_target(target: ReportTarget, kind: EnvelopeKind) -> Result<(), String> {
    if matches!(target, ReportTarget::Markdown)
        && matches!(
            kind,
            EnvelopeKind::Audit | EnvelopeKind::Security | EnvelopeKind::Fix
        )
    {
        return Err(crate::report::saved_markdown_unsupported(kind));
    }
    if matches!(target, ReportTarget::PrComment(_)) && matches!(kind, EnvelopeKind::Fix) {
        return Err(format!(
            "saved {} envelopes do not support --format {}",
            command_label(kind),
            report_target_label(target)
        ));
    }
    if matches!(target, ReportTarget::Review(_))
        && matches!(kind, EnvelopeKind::Security | EnvelopeKind::Fix)
    {
        return Err(format!(
            "saved {} envelopes do not support --format {}",
            command_label(kind),
            report_target_label(target)
        ));
    }
    Ok(())
}

fn validate_saved_report_envelope(
    kind: EnvelopeKind,
    envelope: &serde_json::Value,
) -> Result<(), String> {
    github_annotations::validate_saved_rules(kind, envelope)?;
    match kind {
        EnvelopeKind::Security => fallow_output::validate_saved_security_envelope(envelope),
        EnvelopeKind::Fix if envelope["fixes"].is_array() && envelope["total_fixed"].is_u64() => {
            Ok(())
        }
        EnvelopeKind::Fix => Err("invalid fix report".into()),
        EnvelopeKind::DeadCode
        | EnvelopeKind::Architecture
        | EnvelopeKind::Duplication
        | EnvelopeKind::Health
        | EnvelopeKind::Audit
        | EnvelopeKind::Combined => {
            crate::report::codeclimate::validate_saved_schema(kind, envelope)
        }
    }
}

/// Render the sticky comment of a live combined run from its JSON envelope,
/// through the same path as `fallow report --from`, so the live comment and
/// the saved render are the same bytes.
pub fn render_live_combined_pr_comment(
    provider: Provider,
    envelope: &serde_json::Value,
    root: &Path,
    report_config: ConfigFlags<'_>,
    output: OutputFormat,
) -> ExitCode {
    render_saved_ci_target(
        ReportTarget::PrComment(provider),
        provider,
        EnvelopeKind::Combined,
        envelope,
        root,
        report_config,
        None,
        output,
        None,
        EXIT_OK,
    )
}

#[expect(
    clippy::too_many_arguments,
    reason = "saved CI dispatch carries the parsed envelope context without rebuilding it"
)]
fn render_saved_ci_target(
    target: ReportTarget,
    provider: Provider,
    kind: EnvelopeKind,
    envelope: &serde_json::Value,
    root: &Path,
    report_config: ConfigFlags<'_>,
    resolver: Option<&crate::report::OwnershipResolver>,
    output: OutputFormat,
    mutation: Option<MutationSurface<'_>>,
    exit_code: u8,
) -> ExitCode {
    let (conclusion, status_message) = match saved_ci_conclusion(kind, envelope) {
        Ok(value) => value,
        Err(error) => {
            return crate::emit_known_failure(
                &error,
                INVALID_INPUT,
                output,
                telemetry::FailureReason::Validation,
            );
        }
    };
    // The comment and the job summary render from one envelope, so a run whose
    // gate failed must not say "Quality gate passed" on the surface a reviewer
    // actually reads while the summary says it failed. The gate line is carried
    // as the status note. The check run never becomes a failure because of it.
    let status_message = saved_status_message(
        envelope,
        status_message,
        // The resolver exists exactly when the saved envelope was grouped, and
        // carries the same mode label the live render prints. The flattened
        // grouped dead-code envelope no longer has `grouped_by` to read.
        resolver.map(crate::report::OwnershipResolver::mode_label),
    );
    let status_message = status_message.as_deref();
    let config_patterns = crate::report::config_pattern_text::envelope_diagnostics(envelope);
    if kind == EnvelopeKind::Security && matches!(target, ReportTarget::PrComment(_)) {
        return crate::report::ci::pr_comment::print_security_pr_comment(
            provider,
            envelope,
            crate::report::ci::pr_comment::PrCommentStatus {
                message: status_message,
                gates: &crate::report::gate_outcome_text::gate_rows(envelope),
                config_patterns: &config_patterns,
                audit_gate: None,
                evidence: crate::report::ci::pr_comment::RunEvidence::of_run(false, exit_code),
                approved_changes: &[],
            },
            mutation,
        );
    }
    let findings = match crate::report::codeclimate::envelope_codeclimate_findings_with_config(
        kind,
        envelope,
        root,
        report_config,
        resolver,
    ) {
        Ok(findings) => findings,
        Err(error) => {
            return crate::emit_known_failure(
                &error,
                INVALID_INPUT,
                output,
                telemetry::FailureReason::Validation,
            );
        }
    };
    let command = command_label(kind);
    let audit_gate = (kind == EnvelopeKind::Audit)
        .then(|| crate::report::ci::review::AuditGatePolicy::from_audit_envelope(envelope))
        .flatten();
    let gates = crate::report::gate_outcome_text::gate_rows(envelope);
    let review_notes = crate::report::ci::review::ReviewSummaryNotes {
        message: status_message,
        config_patterns: &config_patterns,
        audit_gate,
        gates: &gates,
        exit_code,
    };
    let approved_changes = saved_approved_changes(kind, envelope);
    match target {
        ReportTarget::PrComment(_) => {
            crate::report::ci::pr_comment::print_pr_comment_with_mutation(
                command,
                provider,
                &findings,
                conclusion,
                crate::report::ci::pr_comment::PrCommentStatus {
                    message: status_message,
                    gates: &gates,
                    config_patterns: &config_patterns,
                    audit_gate,
                    evidence: crate::report::ci::pr_comment::RunEvidence::of_run(
                        kind == EnvelopeKind::Audit && envelope["changed_files_count"] == 0,
                        exit_code,
                    ),
                    approved_changes: &approved_changes,
                },
                mutation,
            )
        }
        ReportTarget::Review(_) => crate::report::ci::review::print_review_envelope_with_mutation(
            command,
            provider,
            &findings,
            conclusion,
            review_notes,
            mutation,
        ),
        _ => unreachable!("saved CI target dispatch only accepts comment and review targets"),
    }
}

fn saved_approved_changes(
    kind: EnvelopeKind,
    envelope: &serde_json::Value,
) -> Vec<fallow_output::ApprovedRuleChange> {
    if kind != EnvelopeKind::Audit {
        return Vec::new();
    }
    envelope
        .get("diff_risk")
        .and_then(|section| section.get("approved_changes"))
        .cloned()
        .and_then(|value| serde_json::from_value(value).ok())
        .unwrap_or_default()
}

/// The status note a comment body rendered from `envelope` carries.
///
/// The saved render reaches it through [`saved_ci_conclusion`] and
/// [`saved_status_message`]. The live combined comment renders its own body and
/// calls this function on the envelope that `--format json` would print, so the
/// two bodies state the same clauses in the same order.
pub fn envelope_status_note(
    kind: EnvelopeKind,
    envelope: &serde_json::Value,
    grouping_dropped: Option<&str>,
) -> Result<Option<String>, String> {
    let (_, existing) = saved_ci_conclusion(kind, envelope)?;
    Ok(saved_status_message(envelope, existing, grouping_dropped))
}

/// The note a saved envelope's comment and review bodies carry: the existing
/// type-aware message, the baseline advisory, the gate verdict, whether the run
/// did what it was asked, a grouping this target cannot carry, or any
/// combination of them.
///
/// Additive to whatever `saved_ci_conclusion` already produced, so the
/// type-aware message keeps its place and the later clauses join it rather than
/// replacing it. Joined by the same function the live path uses, because the
/// two renders are one contract, and the clause order therefore matches
/// `report::ci_status_note`, which is what `the_live_and_saved_notes_agree`
/// pins.
///
/// The requests are read through `summary_line_for_saved_render`, because the
/// diff filter governing THIS body was resolved by this process rather than by
/// the run that saved the envelope.
fn saved_status_message(
    envelope: &serde_json::Value,
    existing: Option<&'static str>,
    grouping_dropped: Option<&str>,
) -> Option<String> {
    crate::report::join_status_clauses(&[
        existing,
        crate::report::baseline_advisory_text::advisory_line(envelope).as_deref(),
        crate::report::gate_outcome_text::summary_line(envelope).as_deref(),
        crate::report::request_outcome_text::summary_line_for_saved_render(envelope).as_deref(),
        grouping_dropped
            .map(crate::report::grouping_note::dropped_grouping_clause)
            .as_deref(),
    ])
}

fn validate_shared_state_report(
    envelope: &serde_json::Value,
    target: ReportTarget,
    output: OutputFormat,
) -> Result<(), ExitCode> {
    match fallow_output::shared_state::validate_saved(envelope) {
        Ok(true) if !matches!(target, ReportTarget::Markdown) => {
            return Err(invalid_report_input(
                "saved shared-state inventory supports markdown output only",
                output,
                telemetry::FailureReason::UnsupportedFormat,
            ));
        }
        Err(error) => {
            return Err(invalid_report_input(
                &error,
                output,
                telemetry::FailureReason::Validation,
            ));
        }
        _ => {}
    }
    Ok(())
}

#[cfg(test)]
mod status_note_tests {
    use fallow_output::{
        BaselineScopeReasons, BaselineStaleness, BaselineStalenessAdvisory, GateName, GateOutcome,
        GateOutcomes, GateStatus,
    };

    fn rotted_baseline() -> BaselineStaleness {
        BaselineStaleness {
            baseline_entries: 8,
            matched_entries: 0,
            stale_entries: 8,
            tightenable_entries: None,
            current_findings: 6,
            remaining_findings: None,
            change_scoped: false,
            stale: true,
            warning: BaselineStalenessAdvisory::ZeroOverlap,
            gate_trips: true,
            moved_entries: 0,
            unrecognised_format: false,
            saved_by: None,
            format: None,
            scope_reasons: BaselineScopeReasons::empty(),
            source: None,
        }
    }

    fn gates() -> GateOutcomes {
        let mut gates = GateOutcomes::new();
        gates.insert(
            GateName::Regression,
            GateOutcome::measured(GateStatus::Fail, true, 5.0, 0.0),
        );
        gates
    }

    fn requests() -> fallow_output::RequestOutcomes {
        let mut requests = fallow_output::RequestOutcomes::new();
        requests.insert(
            fallow_output::RequestName::ChangedSince,
            fallow_output::RequestOutcome::not_applied(
                fallow_output::RequestName::ChangedSince,
                "origin/main",
                "invalid-ref",
                "--changed-since 'origin/main' was ignored.",
            ),
        );
        requests.insert(
            fallow_output::RequestName::DiffFilter,
            fallow_output::RequestOutcome::applied(
                fallow_output::RequestName::DiffFilter,
                "--diff-file pr.diff",
            ),
        );
        requests
    }

    /// A grouped envelope rendered into a body that cannot carry groups says
    /// so, and says it identically whether the body was rendered live or from
    /// the saved envelope (issue #2691).
    #[test]
    fn the_live_and_saved_grouping_notes_agree() {
        let envelope = serde_json::json!({ "kind": "health" });
        let saved = super::saved_status_message(&envelope, None, Some("owner"))
            .expect("a grouped render has something to say");
        assert_eq!(
            Some(saved.clone()),
            crate::report::ci_status_note(None, None, None, None, Some("owner")),
        );
        assert!(
            saved.contains("--group-by owner was requested"),
            "the requested mode reaches the rendered body: {saved}"
        );

        assert!(super::saved_status_message(&envelope, None, None).is_none());
    }

    /// The same parity for the run's requests, and for a body that carries
    /// every clause at once: the clause order is part of the contract, not an
    /// accident of which renderer ran.
    #[test]
    fn the_live_and_saved_request_notes_agree() {
        let requests = requests();
        let envelope = serde_json::json!({ "request_outcomes": requests });
        assert_eq!(
            super::saved_status_message(&envelope, None, None),
            crate::report::ci_status_note(None, None, None, Some(&requests), None),
        );

        let gates = gates();
        let both = serde_json::json!({
            "gate_outcomes": gates,
            "request_outcomes": requests,
        });
        let saved = super::saved_status_message(&both, Some("Note."), Some("package"))
            .expect("a note for a run with something to say");
        assert_eq!(
            Some(saved.clone()),
            crate::report::ci_status_note(
                Some("Note."),
                None,
                Some(&gates),
                Some(&requests),
                Some("package")
            ),
        );
        assert!(
            saved.starts_with("Note. Gates:"),
            "the type-aware message keeps its place ahead of the verdicts: {saved}"
        );
        assert!(
            saved.contains("Request outcomes: not applied changed-since (invalid-ref)"),
            "an unapplied request reaches the rendered body: {saved}"
        );
        assert!(
            saved.ends_with("run --format json for the grouped envelope."),
            "the grouping clause comes last: {saved}"
        );
    }

    /// The whole note at once, in the order the two renderers must agree on:
    /// the type-aware message, the baseline advisory, the gates, the requests
    /// and last the grouping this target could not carry.
    #[test]
    fn the_live_and_saved_notes_agree_on_all_five_clauses() {
        let staleness = rotted_baseline();
        let mut gates = GateOutcomes::new();
        gates.insert(
            GateName::StaleBaseline,
            GateOutcome::new(GateStatus::Fail, true),
        );
        let requests = requests();
        let envelope = serde_json::json!({
            "baseline_staleness": staleness,
            "gate_outcomes": gates,
            "request_outcomes": requests,
        });
        let advisory =
            crate::report::baseline_advisory_text::advisory_line_for_staleness(Some(&staleness));

        let saved = super::saved_status_message(&envelope, Some("Note."), Some("package"))
            .expect("every clause is present");

        assert_eq!(
            Some(saved.clone()),
            crate::report::ci_status_note(
                Some("Note."),
                advisory.as_deref(),
                Some(&gates),
                Some(&requests),
                Some("package")
            ),
        );
        let baseline = saved
            .find("**Baseline matched nothing.**")
            .expect("the baseline advisory");
        let gate = saved.find("Gates:").expect("the gate inventory");
        let request = saved
            .find("Request outcomes:")
            .expect("the request inventory");
        let grouping = saved.find("Grouping: --group-by").expect("the grouping");
        assert!(saved.starts_with("Note. "), "{saved}");
        assert!(
            baseline < gate && gate < request && request < grouping,
            "{saved}"
        );
    }

    /// A run with nothing to state must not gain an empty blockquote, so a body
    /// produced before any of these objects existed stays byte-identical.
    #[test]
    fn an_envelope_with_no_verdict_carries_no_note() {
        let envelope = serde_json::json!({ "kind": "dead-code" });
        assert!(super::saved_status_message(&envelope, None, None).is_none());
        assert!(crate::report::ci_status_note(None, None, None, None, None).is_none());
    }
}

fn saved_ci_conclusion(
    kind: EnvelopeKind,
    envelope: &serde_json::Value,
) -> Result<(Option<PrDecisionConclusion>, Option<&'static str>), String> {
    let type_aware = crate::report::ci::saved_type_aware_metadata(envelope)?;
    if type_aware
        .iter()
        .any(|meta| crate::report::ci::required_type_aware_incomplete(Some(meta)))
        || envelope
            .pointer("/gate_outcomes/type-aware-require/status")
            .and_then(serde_json::Value::as_str)
            == Some("fail")
    {
        return Ok((
            Some(PrDecisionConclusion::Failure),
            Some(crate::report::ci::TYPE_AWARE_INCOMPLETE_MESSAGE),
        ));
    }
    if kind != EnvelopeKind::Audit {
        return Ok((None, None));
    }
    let verdict = envelope
        .get("verdict")
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| "saved audit envelope is missing its `verdict`".to_owned())?;
    let conclusion = match verdict {
        "pass" => PrDecisionConclusion::Success,
        "warn" => PrDecisionConclusion::Neutral,
        "fail" => PrDecisionConclusion::Failure,
        other => {
            return Err(format!(
                "saved audit envelope has unsupported verdict `{other}`"
            ));
        }
    };
    Ok((Some(conclusion), None))
}

const fn command_label(kind: EnvelopeKind) -> &'static str {
    match kind {
        EnvelopeKind::DeadCode => "dead-code",
        EnvelopeKind::Architecture => "architecture",
        EnvelopeKind::Duplication => "duplication",
        EnvelopeKind::Health => "health",
        EnvelopeKind::Audit => "audit",
        EnvelopeKind::Combined => "combined",
        EnvelopeKind::Security => "security",
        EnvelopeKind::Fix => "fix",
    }
}

const fn report_target_label(target: ReportTarget) -> &'static str {
    match target {
        ReportTarget::PrComment(Provider::Github) => "pr-comment-github",
        ReportTarget::PrComment(Provider::Gitlab) => "pr-comment-gitlab",
        ReportTarget::Review(Provider::Github) => "review-github",
        ReportTarget::Review(Provider::Gitlab) => "review-gitlab",
        ReportTarget::GithubAnnotations => "github-annotations",
        ReportTarget::GithubSummary => "github-summary",
        ReportTarget::CodeClimate => "codeclimate",
        ReportTarget::Sarif => "sarif",
        ReportTarget::Markdown => "markdown",
    }
}

#[derive(Debug)]
struct SavedEnvelope {
    envelope: serde_json::Value,
    grouped_by: Option<GroupByMode>,
    /// The wire `exit_code` of the saved run, captured before
    /// `wire::read_report` strips top-level wire metadata.
    exit_code: Option<u8>,
}

pub const NORMALIZED_GROUPED_DEAD_CODE_MARKER: &str = "_fallow_report_normalized_grouped_dead_code";

/// The grouped kinds that `fallow report --from` flattens before it renders:
/// `(grouped kind, flat kind, analysis kind)`.
///
/// Both members of the dead-code family write the same grouped body, so one
/// flatten step serves both and keeps the flat kind of the row.
const GROUPED_SAVED_KINDS: &[(&str, &str, EnvelopeKind)] = &[
    ("dead-code-grouped", "dead-code", EnvelopeKind::DeadCode),
    (
        "architecture-grouped",
        "architecture",
        EnvelopeKind::Architecture,
    ),
];

fn prepare_saved_envelope(
    envelope: serde_json::Value,
    output: OutputFormat,
) -> Result<SavedEnvelope, ExitCode> {
    normalize_saved_envelope(envelope).map_err(|error| {
        crate::emit_known_failure(
            &error,
            INVALID_INPUT,
            output,
            telemetry::FailureReason::Validation,
        )
    })
}

/// The `exit_code` of a saved run. Each current report has one. A report
/// without `protocol_version` can omit it.
fn saved_exit_code(envelope: &serde_json::Value) -> Result<Option<u8>, String> {
    let Some(value) = envelope.get("exit_code") else {
        return if envelope.get("protocol_version").is_some() {
            Err("saved report is missing required field `exit_code`".to_owned())
        } else {
            Ok(None)
        };
    };
    value
        .as_u64()
        .and_then(|code| u8::try_from(code).ok())
        .map(Some)
        .ok_or_else(|| {
            format!("saved report field `exit_code` must be an integer from 0 to 255, got {value}")
        })
}

fn normalize_saved_envelope(mut envelope: serde_json::Value) -> Result<SavedEnvelope, String> {
    let exit_code = saved_exit_code(&envelope)?;
    fallow_output::wire::read_report(&mut envelope)?;
    if let Some(root) = envelope.as_object_mut() {
        root.remove(NORMALIZED_GROUPED_DEAD_CODE_MARKER);
    }
    if matches!(
        envelope["kind"].as_str(),
        Some("dead-code" | "architecture")
    ) {
        normalize_historical_component_counts(&mut envelope)?;
    }
    for key in ["check", "dead_code"] {
        if let Some(section) = envelope.get_mut(key) {
            normalize_historical_component_counts(section)?;
        }
    }
    let grouped_by = envelope
        .get("grouped_by")
        .and_then(serde_json::Value::as_str)
        .and_then(parse_group_by_mode);
    let saved_kind = envelope.get("kind").and_then(serde_json::Value::as_str);
    let Some(&(_, flat_kind, analysis_kind)) = GROUPED_SAVED_KINDS
        .iter()
        .find(|(grouped, _, _)| saved_kind == Some(*grouped))
    else {
        return Ok(SavedEnvelope {
            envelope,
            grouped_by,
            exit_code,
        });
    };
    let strict_schema =
        !crate::report::codeclimate::saved_schema_is_legacy(analysis_kind, &envelope);
    let Some(root) = envelope.as_object_mut() else {
        return Err("saved grouped dead-code envelope must be an object".to_owned());
    };
    let grouped_by = grouped_by.ok_or_else(|| {
        "saved grouped dead-code envelope has an unsupported or missing `grouped_by`".to_owned()
    })?;
    let mut groups_value = root.remove("groups").ok_or_else(|| {
        "saved grouped dead-code envelope is missing required field `groups`".to_owned()
    })?;
    let groups = groups_value.as_array_mut().ok_or_else(|| {
        "saved grouped dead-code envelope field `groups` must be an array".to_owned()
    })?;
    if strict_schema {
        validate_current_grouped_dead_code(root, groups)?;
    }
    root.remove("grouped_by");
    root.insert(
        "kind".to_string(),
        serde_json::Value::String(flat_kind.to_string()),
    );
    root.insert(
        NORMALIZED_GROUPED_DEAD_CODE_MARKER.to_string(),
        serde_json::Value::Bool(true),
    );
    seed_required_categories(root);
    for group in groups {
        let Some(group) = group.as_object() else {
            continue;
        };
        for (key, value) in group {
            if matches!(key.as_str(), "key" | "owners" | "total_findings") {
                continue;
            }
            let Some(items) = value.as_array() else {
                continue;
            };
            let target = root
                .entry(key.clone())
                .or_insert_with(|| serde_json::Value::Array(Vec::new()));
            if let Some(target) = target.as_array_mut() {
                target.extend(items.iter().cloned());
            }
        }
    }
    if !strict_schema {
        normalize_historical_component_counts(&mut envelope)?;
    }
    Ok(SavedEnvelope {
        envelope,
        grouped_by: Some(grouped_by),
        exit_code,
    })
}

/// Give the flat envelope every category array that the typed results require.
///
/// The flatten step builds the category arrays from the groups. An envelope with
/// no groups (a clean `--group-by` run) has no arrays to build them from, so the
/// arrays come from the empty typed results instead.
fn seed_required_categories(root: &mut serde_json::Map<String, serde_json::Value>) {
    let Ok(serde_json::Value::Object(empty)) =
        serde_json::to_value(fallow_types::results::AnalysisResults::default())
    else {
        return;
    };
    for (key, value) in empty {
        if value.is_array() {
            root.entry(key).or_insert(value);
        }
    }
}

fn validate_current_grouped_dead_code(
    root: &mut serde_json::Map<String, serde_json::Value>,
    groups: &mut [serde_json::Value],
) -> Result<(), String> {
    let root_total = root
        .get("total_findings")
        .and_then(serde_json::Value::as_u64)
        .ok_or_else(|| {
            "saved grouped dead-code envelope is missing a non-negative integer `total_findings`"
                .to_owned()
        })?;
    let mut declared_grouped_total = 0_u64;
    let mut current_grouped_total = 0_u64;
    let mut historical_grouped_total = 0_u64;
    let mut previous_grouped_total = 0_u64;
    for (index, group) in groups.iter().enumerate() {
        let Some(group_object) = group.as_object() else {
            return Err(format!(
                "saved grouped dead-code envelope group {index} must be an object"
            ));
        };
        if !group_object
            .get("key")
            .is_some_and(serde_json::Value::is_string)
        {
            return Err(format!(
                "saved grouped dead-code envelope group {index} is missing a string `key`"
            ));
        }
        let declared_total = group_object
            .get("total_findings")
            .and_then(serde_json::Value::as_u64)
            .ok_or_else(|| {
                format!(
                    "saved grouped dead-code envelope group {index} is missing a non-negative integer `total_findings`"
                )
            })?;
        let results =
            fallow_types::results::AnalysisResults::deserialize(group)
                .map_err(|error| {
                    format!(
                        "saved grouped dead-code envelope group {index} is incompatible with this Fallow version: {error}"
                    )
                })?;
        let (actual_total, previous_total, historical_total) = saved_component_totals(&results);
        if ![actual_total, previous_total, historical_total].contains(&declared_total) {
            return Err(format!(
                "saved grouped dead-code envelope group {index} declares {declared_total} findings but contains {actual_total}"
            ));
        }
        declared_grouped_total = declared_grouped_total.saturating_add(declared_total);
        current_grouped_total = current_grouped_total.saturating_add(actual_total);
        historical_grouped_total = historical_grouped_total.saturating_add(historical_total);
        previous_grouped_total = previous_grouped_total.saturating_add(previous_total);
    }
    if root_total != declared_grouped_total
        || ![
            current_grouped_total,
            previous_grouped_total,
            historical_grouped_total,
        ]
        .contains(&root_total)
    {
        return Err(format!(
            "saved grouped dead-code envelope declares {root_total} findings but its groups contain {declared_grouped_total} under inconsistent count policies"
        ));
    }
    if root_total != current_grouped_total {
        reject_current_component_counters(
            root.get("summary"),
            root_total != previous_grouped_total,
        )?;
        for group in groups {
            normalize_historical_component_counts(group)?;
        }
        root.insert("total_findings".to_owned(), current_grouped_total.into());
    }
    Ok(())
}

fn saved_component_totals(results: &fallow_types::results::AnalysisResults) -> (u64, u64, u64) {
    let current = u64::try_from(results.total_findings()).unwrap_or(u64::MAX);
    let shape_errors = u64::try_from(
        results.enforced_thin_wrapper_count() + results.enforced_duplicate_prop_shape_count(),
    )
    .unwrap_or(u64::MAX);
    let prop_errors = u64::try_from(results.enforced_prop_drilling_count()).unwrap_or(u64::MAX);
    let previous = current.saturating_sub(shape_errors);
    (current, previous, previous.saturating_sub(prop_errors))
}

fn reject_current_component_counters(
    summary: Option<&serde_json::Value>,
    migrate_prop: bool,
) -> Result<(), String> {
    for key in fallow_types::results::ERROR_ONLY_RESULT_KEYS {
        if *key == "prop_drilling_chains" && !migrate_prop {
            continue;
        }
        if summary.is_some_and(|summary| summary.get(key).is_some()) {
            return Err("saved dead-code envelope has a current component counter but an inconsistent finding total".to_owned());
        }
    }
    Ok(())
}

/// Earlier schema-10 producers excluded some explicit component-health errors
/// from totals. Positive summary counters distinguish the current policies.
fn normalize_historical_component_counts(envelope: &mut serde_json::Value) -> Result<(), String> {
    let Some(declared) = envelope
        .get("total_findings")
        .and_then(serde_json::Value::as_u64)
    else {
        return Ok(());
    };
    let Ok(results) = fallow_types::results::AnalysisResults::deserialize(&*envelope) else {
        return Ok(());
    };
    let (current, previous, historical) = saved_component_totals(&results);
    if declared == current || ![previous, historical].contains(&declared) {
        return Ok(());
    }
    reject_current_component_counters(envelope.get("summary"), declared != previous)?;
    if let Some(summary) = envelope
        .get_mut("summary")
        .and_then(serde_json::Value::as_object_mut)
    {
        if summary
            .get("total_findings")
            .is_some_and(|total| total.as_u64() != Some(declared))
        {
            return Err("saved dead-code summary has an inconsistent finding total".to_owned());
        }
        summary.insert("total_findings".to_owned(), current.into());
        for (key, count) in [
            (
                "prop_drilling_chains",
                results.enforced_prop_drilling_count(),
            ),
            ("thin_wrappers", results.enforced_thin_wrapper_count()),
            (
                "duplicate_prop_shapes",
                results.enforced_duplicate_prop_shape_count(),
            ),
        ] {
            if count > 0 {
                summary.insert(key.to_owned(), count.into());
            }
        }
    }
    envelope["total_findings"] = current.into();
    Ok(())
}

fn parse_group_by_mode(value: &str) -> Option<GroupByMode> {
    match value {
        "owner" => Some(GroupByMode::Owner),
        "directory" => Some(GroupByMode::Directory),
        "package" => Some(GroupByMode::Package),
        "section" => Some(GroupByMode::Section),
        _ => None,
    }
}

fn saved_group_resolver(
    kind: EnvelopeKind,
    grouped_by: Option<GroupByMode>,
    root: &Path,
    report_config: ConfigFlags<'_>,
    output: OutputFormat,
) -> Result<Option<crate::report::OwnershipResolver>, ExitCode> {
    if kind == EnvelopeKind::Health
        && matches!(
            output,
            OutputFormat::Markdown | OutputFormat::GithubAnnotations | OutputFormat::GithubSummary
        )
    {
        return Ok(None);
    }
    if kind == EnvelopeKind::Combined && !matches!(output, OutputFormat::Markdown) {
        return Ok(None);
    }
    let explicit = report_config.explicit(root);
    // The discovered config is loaded only when the explicit config gives no
    // CODEOWNERS path, as before. The explicit config, when it loads, is the
    // only source of `workspaces.patterns`.
    let discovered = explicit
        .as_ref()
        .is_none_or(|config| config.codeowners.is_none())
        .then(|| report_config.discovered(root))
        .flatten();
    let codeowners = explicit
        .as_ref()
        .into_iter()
        .chain(&discovered)
        .find_map(|config| {
            Some(crate::codeowners::CodeOwnersPath {
                path: config.codeowners.as_deref()?,
                base: config.config_base(root),
            })
        });
    let workspace_patterns = explicit
        .as_ref()
        .or(discovered.as_ref())
        .and_then(|config| config.workspaces.as_ref())
        .map_or(&[][..], |workspaces| workspaces.patterns.as_slice());
    let ignore_workspaces = explicit
        .as_ref()
        .or(discovered.as_ref())
        .map_or_default(|config| {
            fallow_config::IgnoreWorkspacesMatcher::compile(&config.ignore_workspaces)
        });
    crate::runtime_support::build_ownership_resolver_for_mode(
        grouped_by,
        root,
        codeowners,
        workspace_patterns,
        &ignore_workspaces,
        output,
    )
}

#[derive(Clone, Copy)]
enum ReportTarget {
    GithubAnnotations,
    GithubSummary,
    CodeClimate,
    Sarif,
    Markdown,
    PrComment(Provider),
    Review(Provider),
}

impl ReportTarget {
    /// Whether the target prints a finding level that can come from the
    /// config, so a saved finding without its own level needs a stderr note.
    const fn renders_severity(self) -> bool {
        !matches!(
            self,
            Self::GithubAnnotations | Self::GithubSummary | Self::Markdown
        )
    }
}

fn load_envelope(from: &Path, output: OutputFormat) -> Result<serde_json::Value, ExitCode> {
    let source = std::fs::read_to_string(from).map_err(|err| {
        crate::emit_known_failure(
            &format!("failed to read {}: {err}", from.display()),
            INVALID_INPUT,
            output,
            telemetry::FailureReason::Validation,
        )
    })?;
    let envelope: serde_json::Value = serde_json::from_str(&source).map_err(|err| {
        crate::emit_known_failure(
            &format!(
                "{} is not valid JSON ({err}); generate it with `fallow ... --format json`",
                from.display()
            ),
            INVALID_INPUT,
            output,
            telemetry::FailureReason::Validation,
        )
    })?;
    if envelope.get("error").and_then(serde_json::Value::as_bool) == Some(true) {
        let message = envelope
            .get("message")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("the original run did not include an error message");
        let code = envelope.get("code").and_then(serde_json::Value::as_str);
        // Exit codes 0 and 1 mean success, so a saved failure never maps to them.
        let exit_code = envelope
            .get("exit_code")
            .and_then(serde_json::Value::as_u64)
            .and_then(|code| u8::try_from(code).ok())
            .filter(|code| *code >= 2)
            .unwrap_or(2);
        let label = code.map_or_else(String::new, |code| format!(" [{code}]"));
        let mut error = fallow_output::ProgrammaticError::new(
            format!("saved Fallow run failed{label}: {message}"),
            exit_code,
        );
        if let Some(code) = code {
            error = error.with_code(code);
        }
        if let Some(help) = envelope.get("help").and_then(serde_json::Value::as_str) {
            error = error.with_help(help);
        }
        crate::run_facts::observe(|facts| {
            facts.note_failure_reason(telemetry::FailureReason::Validation);
        });
        return Err(crate::error::emit_programmatic_error(
            &error,
            output,
            crate::error::requested_json_style(),
        ));
    }
    // A lean document has capped tables and grouped diagnostics, so a report
    // from it would show part of the run as the whole run.
    if envelope.get("profile").and_then(serde_json::Value::as_str)
        == Some(fallow_output::LEAN_PROFILE)
    {
        return Err(crate::emit_known_failure(
            &format!(
                "{} is a `--lean` document; save the run without `--lean` for `fallow report`",
                from.display()
            ),
            INVALID_INPUT,
            output,
            telemetry::FailureReason::Validation,
        ));
    }
    Ok(envelope)
}

fn envelope_kind(
    envelope: &serde_json::Value,
    from: &Path,
    output: OutputFormat,
) -> Result<EnvelopeKind, ExitCode> {
    let Some(kind) = envelope.get("kind").and_then(serde_json::Value::as_str) else {
        return Err(crate::emit_known_failure(
            &format!(
                "{} is not a fallow results envelope (missing top-level `kind`); \
                 generate it with `fallow ... --format json`",
                from.display()
            ),
            INVALID_INPUT,
            output,
            telemetry::FailureReason::Validation,
        ));
    };
    parse_envelope_kind(kind).ok_or_else(|| {
        crate::emit_known_failure(
            &format!(
                "unsupported envelope kind `{kind}` in {}; fallow report renders dead-code, \
                 architecture, duplication, health, audit, audit-brief, security, fix, and combined envelopes",
                from.display()
            ),
            INVALID_INPUT,
            output,
            telemetry::FailureReason::Validation,
        )
    })
}

fn parse_envelope_kind(kind: &str) -> Option<EnvelopeKind> {
    match kind {
        "dead-code" => Some(EnvelopeKind::DeadCode),
        "architecture" => Some(EnvelopeKind::Architecture),
        "duplication" => Some(EnvelopeKind::Duplication),
        "health" => Some(EnvelopeKind::Health),
        "audit" | "audit-brief" => Some(EnvelopeKind::Audit),
        "security" => Some(EnvelopeKind::Security),
        "combined" => Some(EnvelopeKind::Combined),
        "fix" => Some(EnvelopeKind::Fix),
        _ => None,
    }
}

/// Validate any caller-supplied `gate_outcomes` on a saved `audit-brief`
/// envelope and synthesize in-memory gates when absent.
fn prepare_audit_brief_gate_outcomes(
    kind: EnvelopeKind,
    envelope: &mut serde_json::Value,
    saved_exit_code: Option<u8>,
) -> Result<(), String> {
    validate_audit_brief_gate_outcomes(kind, envelope, saved_exit_code)?;
    synthesize_audit_brief_gate_outcomes(kind, envelope, saved_exit_code);
    Ok(())
}

/// Reject caller-supplied `gate_outcomes` on a saved `audit-brief` envelope
/// when it is malformed or contradicts the brief's `verdict` or `exit_code`.
fn validate_audit_brief_gate_outcomes(
    kind: EnvelopeKind,
    envelope: &serde_json::Value,
    saved_exit_code: Option<u8>,
) -> Result<(), String> {
    if kind != EnvelopeKind::Audit
        || envelope.get("kind").and_then(serde_json::Value::as_str) != Some("audit-brief")
    {
        return Ok(());
    }
    let Some(gates_value) = envelope.get("gate_outcomes") else {
        return Ok(());
    };
    let Some(gates) = gates_value.as_object() else {
        return Err(
            "saved audit-brief envelope field `gate_outcomes` must be an object".to_owned(),
        );
    };
    let verdict = envelope.get("verdict").and_then(serde_json::Value::as_str);
    if let Some(audit_verdict) = gates.get("audit-verdict") {
        let status = audit_verdict
            .get("status")
            .and_then(serde_json::Value::as_str);
        if status != verdict {
            return Err(
                "saved audit-brief envelope `gate_outcomes.audit-verdict.status` contradicts `verdict`"
                    .to_owned(),
            );
        }
    }
    if saved_exit_code.is_some_and(|code| code != 0) {
        let any_failed = gates.values().any(|entry| {
            entry.get("status").and_then(serde_json::Value::as_str) == Some("fail")
                && entry
                    .get("enforced")
                    .and_then(serde_json::Value::as_bool)
                    .unwrap_or(true)
        });
        if !any_failed {
            return Err(
                "saved audit-brief envelope `gate_outcomes` contradicts non-zero `exit_code`"
                    .to_owned(),
            );
        }
    }
    Ok(())
}

/// Populate in-memory `gate_outcomes` for a saved `audit-brief` envelope so
/// replayed GitHub summaries, annotations, and PR surfaces match live
/// `audit --brief` output without altering the advisory brief JSON contract.
fn synthesize_audit_brief_gate_outcomes(
    kind: EnvelopeKind,
    envelope: &mut serde_json::Value,
    saved_exit_code: Option<u8>,
) {
    if kind != EnvelopeKind::Audit
        || envelope.get("kind").and_then(serde_json::Value::as_str) != Some("audit-brief")
        || envelope.get("gate_outcomes").is_some()
    {
        return;
    }
    let Some(verdict) = envelope.get("verdict").and_then(serde_json::Value::as_str) else {
        return;
    };
    let status = match verdict {
        "pass" => fallow_output::GateStatus::Pass,
        "warn" => fallow_output::GateStatus::Warn,
        "fail" => fallow_output::GateStatus::Fail,
        _ => return,
    };
    let mut gates = fallow_output::GateOutcomes::new();
    gates.insert(
        fallow_output::GateName::AuditVerdict,
        fallow_output::GateOutcome::new(status, true),
    );
    let mut type_aware_failed = false;
    if let Ok(metas) = crate::report::ci::saved_type_aware_metadata(envelope) {
        for meta in &metas {
            if let Some(outcome) =
                fallow_engine::programmatic::gates::type_aware_meta_outcome(Some(meta))
            {
                if outcome.fails_run() {
                    type_aware_failed = true;
                }
                gates.insert(fallow_output::GateName::TypeAwareRequire, outcome);
            }
            if meta.queries.iter().any(|query| {
                query.reason_code == Some(fallow_types::semantic::SemanticGapReason::Capacity)
            }) {
                gates.insert(
                    fallow_output::GateName::TypeAwareFallback,
                    fallow_output::GateOutcome::new(fallow_output::GateStatus::Skipped, false),
                );
            }
        }
    }
    // Only an unmet `--type-aware-require` gives a brief this code. An
    // incomplete run gives 2 and fails no gate.
    let gate_failed =
        crate::exit_codes::gate_failed_exit_code(fallow_output::GateName::TypeAwareRequire, true);
    if !type_aware_failed && saved_exit_code == Some(gate_failed) {
        gates.insert(
            fallow_output::GateName::TypeAwareRequire,
            fallow_output::GateOutcome::new(fallow_output::GateStatus::Fail, true),
        );
    }
    if let (Some(root), Ok(value)) = (envelope.as_object_mut(), serde_json::to_value(gates)) {
        root.insert("gate_outcomes".to_owned(), value);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_gate_exit_code_adds_a_failed_gate_to_a_saved_brief() {
        for (exit_code, failed) in [(0, false), (1, true), (2, false)] {
            let mut envelope = serde_json::json!({ "kind": "audit-brief", "verdict": "pass" });
            prepare_audit_brief_gate_outcomes(EnvelopeKind::Audit, &mut envelope, Some(exit_code))
                .expect("a brief without gates is valid");
            let status = &envelope["gate_outcomes"]["type-aware-require"]["status"];
            assert_eq!(
                status == "fail",
                failed,
                "exit code {exit_code}: {envelope}"
            );
        }
    }

    /// Every command that `fallow report --from` renders parses, and its grouped
    /// kind flattens to the flat kind. Every refused command stays refused.
    #[test]
    fn report_from_follows_the_command_envelope_table() {
        use fallow_types::command_surfaces::{COMMAND_ENVELOPES, ReportFrom};

        for row in COMMAND_ENVELOPES {
            match row.report_from {
                ReportFrom::Renders => {
                    let kind = parse_envelope_kind(row.kind).unwrap_or_else(|| {
                        panic!("report --from does not parse kind `{}`", row.kind)
                    });
                    assert_eq!(command_label(kind), row.command);
                    if let Some(grouped) = row.grouped_kind {
                        let normalized = normalize_saved_envelope(serde_json::json!({
                            "kind": grouped,
                            "grouped_by": "directory",
                            "total_findings": 0,
                            "groups": [],
                        }))
                        .unwrap_or_else(|err| panic!("{grouped} does not normalize: {err}"));
                        assert_eq!(normalized.envelope["kind"], row.kind);
                    }
                }
                ReportFrom::Refused(reason) => {
                    assert!(!reason.is_empty(), "{}: empty reason", row.command);
                    assert_eq!(
                        parse_envelope_kind(row.kind),
                        None,
                        "report --from renders `{}`; mark the row Renders",
                        row.kind
                    );
                }
            }
        }
    }

    #[test]
    fn the_mutation_flags_apply_to_the_ci_formats_only() {
        for output in [
            OutputFormat::PrCommentGithub,
            OutputFormat::PrCommentGitlab,
            OutputFormat::ReviewGithub,
            OutputFormat::ReviewGitlab,
            OutputFormat::GithubSummary,
            OutputFormat::GithubAnnotations,
            OutputFormat::CodeClimate,
            OutputFormat::Sarif,
        ] {
            let target = report_target(output).expect("a report target");
            assert_eq!(validate_mutation_target(target), Ok(()), "{output:?}");
        }
        let target = report_target(OutputFormat::Markdown).expect("a report target");
        assert_eq!(
            validate_mutation_target(target),
            Err(
                "--mutation-report and --mutation-not-run apply to the pr-comment, review, github-summary, github-annotations, codeclimate and sarif formats only"
            )
        );
    }

    #[test]
    fn the_mutation_flags_refuse_a_fix_envelope() {
        assert!(validate_mutation_kind(EnvelopeKind::Fix).is_err());
        for kind in [
            EnvelopeKind::DeadCode,
            EnvelopeKind::Architecture,
            EnvelopeKind::Duplication,
            EnvelopeKind::Health,
            EnvelopeKind::Audit,
            EnvelopeKind::Combined,
            EnvelopeKind::Security,
        ] {
            assert_eq!(validate_mutation_kind(kind), Ok(()), "{kind:?}");
        }
    }

    #[test]
    fn a_saved_exit_code_is_valid_or_refused() {
        let protocol = fallow_output::wire::REPORT_PROTOCOL_VERSION;
        let current = |code| serde_json::json!({"protocol_version": protocol, "exit_code": code});
        assert_eq!(saved_exit_code(&current(serde_json::json!(1))), Ok(Some(1)));
        for code in [
            serde_json::json!(300),
            serde_json::json!(-1),
            serde_json::json!("1"),
            serde_json::Value::Null,
        ] {
            assert!(saved_exit_code(&current(code.clone())).is_err(), "{code}");
        }
        assert!(saved_exit_code(&serde_json::json!({"protocol_version": protocol})).is_err());
        assert_eq!(saved_exit_code(&serde_json::json!({})), Ok(None));
    }

    #[test]
    fn parse_envelope_kind_rejects_unknown_and_grouped_kinds() {
        assert_eq!(parse_envelope_kind("dead-code-grouped"), None);
        assert_eq!(parse_envelope_kind("architecture-grouped"), None);
        assert_eq!(parse_envelope_kind("feature-flags"), None);
        assert_eq!(parse_envelope_kind(""), None);
    }

    #[test]
    fn saved_audit_verdict_maps_to_ci_conclusion() {
        for (verdict, expected) in [
            ("pass", PrDecisionConclusion::Success),
            ("warn", PrDecisionConclusion::Neutral),
            ("fail", PrDecisionConclusion::Failure),
        ] {
            let envelope = serde_json::json!({ "verdict": verdict });
            let (conclusion, status) =
                saved_ci_conclusion(EnvelopeKind::Audit, &envelope).expect("audit verdict");
            assert_eq!(conclusion, Some(expected));
            assert_eq!(status, None);
        }
    }

    #[test]
    fn saved_required_incomplete_type_aware_result_fails_closed() {
        let identity = fallow_types::semantic::SemanticAnalysisIdentity {
            completeness: fallow_types::semantic::SemanticCompleteness::Partial,
            ..fallow_types::semantic::SemanticAnalysisIdentity::default()
        };
        let meta = fallow_types::envelope::TypeAwareMeta {
            identity: Some(identity),
            required_completeness: Some(
                fallow_types::semantic::SemanticCompletenessRequirement::Complete,
            ),
            ..fallow_types::envelope::TypeAwareMeta::default()
        };
        let envelope = serde_json::json!({
            "verdict": "pass",
            "_meta": { "type_aware": meta }
        });
        let (conclusion, status) =
            saved_ci_conclusion(EnvelopeKind::Audit, &envelope).expect("type-aware gate");
        assert_eq!(conclusion, Some(PrDecisionConclusion::Failure));
        assert_eq!(
            status,
            Some(crate::report::ci::TYPE_AWARE_INCOMPLETE_MESSAGE)
        );
    }

    #[test]
    fn saved_required_type_aware_result_without_identity_fails_closed() {
        let meta = fallow_types::envelope::TypeAwareMeta {
            required_completeness: Some(
                fallow_types::semantic::SemanticCompletenessRequirement::Complete,
            ),
            ..fallow_types::envelope::TypeAwareMeta::default()
        };
        let envelope = serde_json::json!({
            "_meta": { "type_aware": meta }
        });
        let (conclusion, status) =
            saved_ci_conclusion(EnvelopeKind::DeadCode, &envelope).expect("missing identity gate");
        assert_eq!(conclusion, Some(PrDecisionConclusion::Failure));
        assert_eq!(
            status,
            Some(crate::report::ci::TYPE_AWARE_INCOMPLETE_MESSAGE)
        );
    }

    /// A bare run with `--only-analyses health` writes its type-aware data only at
    /// `_meta.health.type_aware`. A saved copy of it must keep the gate.
    #[test]
    fn saved_combined_health_only_type_aware_result_keeps_the_gate() {
        let meta = fallow_types::envelope::TypeAwareMeta {
            required_completeness: Some(
                fallow_types::semantic::SemanticCompletenessRequirement::Complete,
            ),
            ..fallow_types::envelope::TypeAwareMeta::default()
        };
        let envelope = serde_json::json!({
            "kind": "combined",
            "_meta": { "health": { "type_aware": meta } }
        });
        let (conclusion, status) =
            saved_ci_conclusion(EnvelopeKind::Combined, &envelope).expect("health type-aware gate");
        assert_eq!(conclusion, Some(PrDecisionConclusion::Failure));
        assert_eq!(
            status,
            Some(crate::report::ci::TYPE_AWARE_INCOMPLETE_MESSAGE)
        );
    }

    #[test]
    fn malformed_saved_type_aware_metadata_is_rejected() {
        let mut meta = serde_json::to_value(fallow_types::envelope::TypeAwareMeta::default())
            .expect("serialize type-aware metadata");
        meta["queries"] = serde_json::json!("not-an-array");
        let envelope = serde_json::json!({
            "_meta": { "type_aware": meta }
        });

        let error = saved_ci_conclusion(EnvelopeKind::DeadCode, &envelope)
            .expect_err("malformed type-aware metadata must fail closed");
        assert!(error.contains("saved type-aware metadata at `/_meta/type_aware`"));
        assert!(error.contains("invalid type"));
    }

    #[test]
    fn historical_prop_counts_normalize_without_recomputing_audit_gates() {
        let section: serde_json::Value = serde_json::from_str(include_str!(
            "../tests/integration/fixtures/prop-drilling-advisory-error.json"
        ))
        .unwrap();
        let archive = serde_json::json!({
            "kind": "audit",
            "dead_code": section,
            "summary": {"dead_code_findings": 0, "dead_code_has_errors": false},
            "attribution": {"dead_code_introduced": 0, "dead_code_inherited": 0},
            "verdict": "pass"
        });
        let normalized = normalize_saved_envelope(archive.clone()).unwrap().envelope;
        assert_eq!(normalized["dead_code"]["total_findings"], 1);
        assert_eq!(normalized["dead_code"]["summary"]["total_findings"], 1);
        assert_eq!(
            normalized["dead_code"]["summary"]["prop_drilling_chains"],
            1
        );
        assert_eq!(
            normalized["dead_code"]["prop_drilling_chains"],
            archive["dead_code"]["prop_drilling_chains"]
        );
        for key in ["summary", "attribution", "verdict"] {
            assert_eq!(normalized[key], archive[key]);
        }
        assert_eq!(
            normalize_saved_envelope(normalized.clone())
                .unwrap()
                .envelope,
            normalized
        );
    }

    #[test]
    fn historical_grouped_prop_counts_normalize_with_or_without_schema_metadata() {
        let archive: serde_json::Value = serde_json::from_str(include_str!(
            "../tests/integration/fixtures/prop-drilling-advisory-grouped.json"
        ))
        .unwrap();
        for schema_present in [true, false] {
            let mut input = archive.clone();
            if !schema_present {
                input.as_object_mut().unwrap().remove("schema_version");
            }
            let normalized = normalize_saved_envelope(input).unwrap().envelope;
            assert_eq!(normalized["total_findings"], 1);
            assert_eq!(
                normalized["prop_drilling_chains"],
                archive["groups"][0]["prop_drilling_chains"]
            );
        }
    }

    #[test]
    fn grouped_dead_code_is_flattened_for_saved_renderers() {
        let normalized = normalize_saved_envelope(serde_json::json!({
            "kind": "dead-code-grouped",
            "grouped_by": "owner",
            "total_findings": 1,
            "groups": [{
                "key": "@team",
                "owners": ["@team"],
                "total_findings": 1,
                "unused_files": [{"path": "src/dead.ts", "actions": []}]
            }]
        }))
        .expect("valid grouped envelope");

        assert_eq!(normalized.grouped_by, Some(GroupByMode::Owner));
        assert_eq!(normalized.envelope["kind"], "dead-code");
        assert_eq!(
            normalized.envelope["unused_files"][0]["path"],
            "src/dead.ts"
        );
        assert!(normalized.envelope.get("groups").is_none());
        assert!(normalized.envelope.get("grouped_by").is_none());
        assert_eq!(
            normalized.envelope[NORMALIZED_GROUPED_DEAD_CODE_MARKER],
            true
        );
    }

    #[test]
    fn grouped_architecture_is_flattened_to_architecture() {
        let normalized = normalize_saved_envelope(serde_json::json!({
            "kind": "architecture-grouped",
            "grouped_by": "directory",
            "total_findings": 1,
            "groups": [{
                "key": "src",
                "total_findings": 1,
                "circular_dependencies": [{
                    "files": ["src/a.ts", "src/b.ts"],
                    "length": 2,
                    "line": 1,
                    "col": 0,
                    "actions": []
                }]
            }]
        }))
        .expect("valid grouped architecture envelope");

        assert_eq!(normalized.grouped_by, Some(GroupByMode::Directory));
        assert_eq!(normalized.envelope["kind"], "architecture");
        assert_eq!(
            normalized.envelope["circular_dependencies"][0]["files"][0],
            "src/a.ts"
        );
        assert!(normalized.envelope.get("groups").is_none());
    }

    #[test]
    fn malformed_current_grouped_architecture_fails_before_flattening() {
        let error = normalize_saved_envelope(serde_json::json!({
            "kind": "architecture-grouped",
            "schema_version": fallow_output::wire::render_version("architecture"),
            "version": env!("CARGO_PKG_VERSION"),
            "elapsed_ms": 0,
            "grouped_by": "owner",
            "total_findings": 1,
            "groups": [{
                "key": "@team",
                "total_findings": 1,
                "circular_dependencies": "invalid"
            }]
        }))
        .expect_err("malformed current group must fail closed");

        assert!(error.contains("group 0 is incompatible with this Fallow version"));
    }

    #[test]
    fn malformed_current_grouped_dead_code_fails_before_flattening() {
        let error = normalize_saved_envelope(serde_json::json!({
            "kind": "dead-code-grouped",
            "schema_version": fallow_output::wire::render_version("dead-code"),
            "version": env!("CARGO_PKG_VERSION"),
            "elapsed_ms": 0,
            "grouped_by": "owner",
            "total_findings": 1,
            "groups": [{
                "key": "@team",
                "total_findings": 1,
                "unused_files": [{"path": "src/dead.ts", "actions": []}],
                "unused_exports": "invalid"
            }]
        }))
        .expect_err("malformed current group must fail closed");

        assert!(error.contains("group 0 is incompatible with this Fallow version"));
    }
}
