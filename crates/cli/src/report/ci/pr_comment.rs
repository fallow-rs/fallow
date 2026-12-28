use crate::report::sink::outln;
use std::fmt::Write as _;
use std::process::ExitCode;
use std::sync::OnceLock;

use fallow_output::host::error_emit::write_stderr_line;
#[cfg(test)]
use fallow_output::is_project_level_rule;
pub use fallow_output::{
    CiFinding, CiProvider as Provider, CodeClimateFinding, PR_DECISION_SCHEMA, PR_DETAILS_SCHEMA,
    PrCommentEnvelope, PrCommentLayout, PrCommentTruncation, PrDecisionAnnotation,
    PrDecisionAnnotationLevel, PrDecisionConclusion, PrDecisionDetails, PrDecisionGate,
    PrDecisionSurface, PrDetailsArtifact, PrDetailsRow, PrDetailsSection, command_title,
    findings_from_codeclimate,
};
use fallow_output::{
    MutationCiView, MutationHeading, findings_from_codeclimate_findings, mutation_decision_row,
    mutation_scope_was_empty, render_mutation_section,
};

/// Workspace name, set once by `main()` when the binary is invoked with
/// `--workspace <name>`. Read by `sticky_marker_id` to auto-suffix the
/// sticky-comment marker per workspace, which keeps parallel per-workspace
/// jobs from racing each other's sticky body on the same PR/MR.
///
/// `OnceLock` gives us safe cross-function read-after-set without env-var
/// indirection. Only main writes; readers always observe the post-CLI-parse
/// state.
static WORKSPACE_MARKER: OnceLock<String> = OnceLock::new();

/// Set the workspace marker from a `--workspace` selection list.
///
/// Single workspace -> the name itself, sanitised for marker grammar.
/// N>1 workspaces -> a stable 6-char hex hash of the sorted, comma-joined
/// list, prefixed with `w-`. Sort + join is deterministic so the same
/// selection produces the same suffix across runs; two jobs with disjoint
/// selections get distinct markers and don't race.
pub(crate) fn set_workspace_marker_from_list(values: &[String]) {
    let trimmed: Vec<&str> = values
        .iter()
        .map(|value| value.trim())
        .filter(|value| !value.is_empty())
        .collect();
    if trimmed.is_empty() {
        return;
    }
    let marker = if let [single] = trimmed.as_slice() {
        (*single).to_owned()
    } else {
        let mut sorted = trimmed.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        sorted.sort();
        let joined = sorted.join(",");
        format!("w-{}", short_hex_hash(&joined))
    };
    let _ = WORKSPACE_MARKER.set(marker);
}

/// 6-char FNV-1a hex digest. Stable across Rust versions (FNV is content-
/// determined), short enough for a marker suffix, wide enough that the
/// chance of two real-world workspace selections colliding is ~1/16M.
fn short_hex_hash(value: &str) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in value.bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{:06x}", (hash & 0x00ff_ffff) as u32)
}

/// What a run concluded, as the sticky comment and the decision sidecar carry
/// it: one blockquote note in the body, and one row per armed gate.
///
/// The two travel together because they are two renderings of the same
/// verdict, and a call that carried only the note is exactly how a tripped
/// gate reached the comment but not the Check Run (#2675).
#[derive(Clone, Copy, Default)]
pub struct PrCommentStatus<'a> {
    /// The blockquote note appended to the body: the type-aware message, the
    /// baseline advisory, the gate inventory, or any combination.
    pub message: Option<&'a str>,
    /// One row per gate the run armed, appended to the decision surface's
    /// `gates` array after the command row.
    pub gates: &'a [PrDecisionGate],
    /// The run diagnostics. The unmatched config patterns among them become a
    /// Markdown section after the findings, as in `--format markdown`.
    pub config_patterns: &'a [fallow_config::WorkspaceDiagnostic],
    /// The gate policy of an audit run. The comment uses it to separate
    /// ungated inherited findings and keep non-gating findings from failing
    /// the verdict heading. `None` outside an audit.
    pub audit_gate: Option<super::review::AuditGatePolicy>,
    /// Whether a run without findings is a pass.
    pub evidence: RunEvidence,
}

/// What a run without findings proves.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RunEvidence {
    /// The run checked its scope, so no finding is a pass.
    #[default]
    Complete,
    /// The audit found no changed file against its base.
    NoChange,
    /// The run exited non-zero because a required step did not complete, for
    /// example a baseline that the scope of the run cannot judge.
    Incomplete,
}

impl RunEvidence {
    /// The evidence of a run with `exit_code`. A failed enforced gate also
    /// gives a non-zero code, and the check run names that gate first.
    pub(crate) const fn of_run(no_changed_files: bool, exit_code: u8) -> Self {
        if exit_code != 0 {
            Self::Incomplete
        } else if no_changed_files {
            Self::NoChange
        } else {
            Self::Complete
        }
    }

    /// The title of a check run that has no finding and no failed gate.
    const fn title(self) -> Option<&'static str> {
        match self {
            Self::Complete => None,
            Self::NoChange => Some("No change checked"),
            Self::Incomplete => Some("Quality gate not complete"),
        }
    }
}

/// The mutation evidence that `fallow report --mutation-report` or
/// `--mutation-not-run` joins to a saved render. A live render has none.
#[derive(Clone, Copy)]
pub(crate) struct MutationSurface<'a> {
    /// The view that the section, the decision row and the run notice render.
    pub view: &'a MutationCiView,
    /// The survivor findings on the diff, already capped, with root-relative
    /// paths.
    pub survivors: &'a [CodeClimateFinding],
}

/// The trailing section of a comment or review body: the mutation section,
/// then the config-pattern section, with one blank line between them. The
/// config section alone stays as it is, so a body without mutation evidence
/// does not change.
pub(crate) fn compose_trailing_section(
    mutation: Option<String>,
    config: Option<String>,
) -> Option<String> {
    let Some(mutation) = mutation else {
        return config;
    };
    let parts: Vec<&str> = [Some(mutation.as_str()), config.as_deref()]
        .into_iter()
        .flatten()
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .collect();
    (!parts.is_empty()).then(|| parts.join("\n\n"))
}

/// Render the sticky comment body. `conclusion` is the gate outcome the caller
/// already computed, folded into the severity-derived verdict by the renderer;
/// `None` renders the severity-derived verdict alone.
#[must_use]
pub fn render_pr_comment(
    command: &str,
    provider: Provider,
    findings: &[CiFinding],
    conclusion: Option<PrDecisionConclusion>,
) -> String {
    render_pr_comment_body(command, provider, findings, conclusion, None, None)
}

fn render_pr_comment_body(
    command: &str,
    provider: Provider,
    findings: &[CiFinding],
    conclusion: Option<PrDecisionConclusion>,
    trailing_section: Option<&str>,
    status_note: Option<&str>,
) -> String {
    let input = pr_comment_render_input(
        command,
        provider,
        findings,
        trailing_section,
        status_note,
        pr_comment_layout_from_env(),
    );
    fallow_output::render_pr_comment_with_verdict(&input, conclusion.map(review_conclusion))
}

fn pr_comment_render_input<'a>(
    command: &'a str,
    provider: Provider,
    findings: &'a [CiFinding],
    trailing_section: Option<&'a str>,
    status_note: Option<&'a str>,
    layout: PrCommentLayout,
) -> fallow_output::PrCommentRenderInput<'a> {
    fallow_output::PrCommentRenderInput {
        command,
        provider,
        findings,
        marker_id: sticky_marker_id(),
        max_comments: max_comments(),
        category_for_rule: &category_for_rule,
        docs_url_for_rule: &docs_url_for_rule,
        trailing_section,
        status_note,
        layout,
    }
}

/// [`render_pr_comment`] with the unmatched config patterns and the status
/// note appended, which is the body both integrations post.
///
/// Separate from the printing path so the body a reviewer reads is
/// snapshot-testable: the note carries the baseline advisory and the gate
/// inventory, and those are exactly the clauses a regression would drop.
#[must_use]
pub fn render_pr_comment_with_status_note(
    command: &str,
    provider: Provider,
    findings: &[CiFinding],
    conclusion: Option<PrDecisionConclusion>,
    config_patterns: &[fallow_config::WorkspaceDiagnostic],
    status_message: Option<&str>,
) -> String {
    render_pr_comment_with_mutation(
        command,
        provider,
        findings,
        conclusion,
        PrCommentStatus {
            message: status_message,
            gates: &[],
            config_patterns,
            audit_gate: None,
            evidence: RunEvidence::Complete,
        },
        None,
    )
}

/// [`render_pr_comment_with_status_note`] with the mutation section before
/// the config-pattern section, when a saved render joins mutation evidence.
fn render_pr_comment_with_mutation(
    command: &str,
    provider: Provider,
    findings: &[CiFinding],
    conclusion: Option<PrDecisionConclusion>,
    status: PrCommentStatus<'_>,
    mutation: Option<&MutationCiView>,
) -> String {
    let section = compose_trailing_section(
        mutation
            .filter(|view| !mutation_scope_was_empty(view))
            .map(|view| {
                let heading = match pr_comment_layout_from_env() {
                    PrCommentLayout::Compact => MutationHeading::CompactComment,
                    _ => MutationHeading::Comment,
                };
                render_mutation_section(view, heading)
            }),
        crate::report::config_pattern_text::markdown_section(status.config_patterns),
    );
    let heading = heading_conclusion(conclusion, status.gates);
    render_pr_comment_body(
        command,
        provider,
        findings,
        heading,
        section.as_deref(),
        status.message,
    )
}

/// The conclusion that the comment heading states.
///
/// A gate row is `Failure` only when the run enforced that gate and it failed,
/// so the CLI exited non-zero. The diff filter can drop every finding from the
/// body of such a run. Without this fold, the heading then says "Quality gate
/// passed" while the CLI exit fails the job. The check run does
/// not take this `Failure`: see [`check_run_conclusion`].
///
/// The heading follows the CLI exit code. A CI job can also enforce
/// conditions outside this report.
fn heading_conclusion(
    conclusion: Option<PrDecisionConclusion>,
    gates: &[PrDecisionGate],
) -> Option<PrDecisionConclusion> {
    if gates
        .iter()
        .any(|gate| gate.status == PrDecisionConclusion::Failure)
    {
        return Some(PrDecisionConclusion::Failure);
    }
    conclusion
}

/// The conclusion of the check run.
///
/// The caller derives `conclusion` from the findings. `Success` is wrong when
/// the run failed an enforced gate without a finding, for example a stale
/// baseline, or when its evidence is not complete. Both give `Neutral`, as a
/// failed gate with findings does, so an advisory check does not become a
/// merge blocker.
fn check_run_conclusion(
    conclusion: PrDecisionConclusion,
    gates: &[PrDecisionGate],
    evidence: RunEvidence,
) -> PrDecisionConclusion {
    let gate_failed =
        heading_conclusion(Some(conclusion), gates) == Some(PrDecisionConclusion::Failure);
    if conclusion == PrDecisionConclusion::Success
        && (gate_failed || evidence != RunEvidence::Complete)
    {
        PrDecisionConclusion::Neutral
    } else {
        conclusion
    }
}

/// The evidence of the run together with its mutation evidence. A mutation
/// run that failed or stopped also fails the CI job.
fn run_evidence(status: PrCommentStatus<'_>, mutation: Option<&MutationCiView>) -> RunEvidence {
    let mutation_failed = mutation
        .is_some_and(|view| mutation_decision_row(view).status == PrDecisionConclusion::Failure);
    let verdict_skipped = status
        .gates
        .iter()
        .any(|gate| gate.id == "audit-verdict" && gate.status == PrDecisionConclusion::Skipped);
    match status.evidence {
        _ if mutation_failed => RunEvidence::Incomplete,
        RunEvidence::Complete if verdict_skipped => RunEvidence::NoChange,
        evidence => evidence,
    }
}

/// Map a fallow rule id to its category for sticky-comment grouping.
///
/// Single source of truth lives on `RuleDef::category` in `explain.rs`. This
/// helper does the lookup so callers don't need to know about the registry;
/// the look-up-then-fallback shape also keeps the renderer working for
/// rules a downstream consumer added without registering (rare). An
/// unregistered rule id is an absence of information, not evidence of
/// unreachable code, so it lands in "Other" rather than inflating the
/// "Dead code" section.
#[must_use]
fn category_for_rule(rule_id: &str) -> &'static str {
    crate::explain::rule_by_id(rule_id).map_or("Other", |def| def.category)
}

/// The docs URL of a registered rule, for the rule links of the comment and
/// the review.
pub(crate) fn docs_url_for_rule(rule_id: &str) -> Option<String> {
    crate::explain::rule_by_id(rule_id).map(crate::explain::rule_docs_url)
}

fn max_comments() -> usize {
    std::env::var("FALLOW_MAX_COMMENTS")
        .ok()
        .and_then(|value| value.parse::<usize>().ok())
        .unwrap_or(50)
}

#[must_use]
fn pr_comment_layout_from_env() -> PrCommentLayout {
    match std::env::var("FALLOW_PR_COMMENT_LAYOUT").as_deref() {
        Ok("compact") => PrCommentLayout::Compact,
        Ok("gate-only") => PrCommentLayout::GateOnly,
        Ok("details") => PrCommentLayout::Details,
        _ => PrCommentLayout::Default,
    }
}

/// Compute the sticky-comment marker id. Precedence (highest first):
///
/// 1. `FALLOW_COMMENT_ID` set by the user explicitly: use as-is.
/// 2. `WORKSPACE_MARKER` populated by `main()` from `--workspace <name>`:
///    suffix the default to avoid colliding with a sibling per-workspace
///    job's sticky on the same PR/MR.
/// 3. Plain `fallow-results`.
///
/// The collision case (2) is the common monorepo shape: parallel jobs each
/// run fallow scoped to one workspace package and post their own sticky.
/// Without a per-workspace suffix every job edits the same marker, racing
/// each other's bodies on every CI re-run.
fn sticky_marker_id() -> String {
    if let Ok(value) = std::env::var("FALLOW_COMMENT_ID")
        && !value.trim().is_empty()
    {
        return value;
    }
    let suffix = WORKSPACE_MARKER
        .get()
        .map(|value| value.trim())
        .filter(|value| !value.is_empty())
        .map(sanitize_marker_segment);
    match suffix {
        Some(workspace) => format!("fallow-results-{workspace}"),
        None => "fallow-results".to_owned(),
    }
}

/// Strip characters that would break the HTML-comment marker. The marker
/// shape is `<!-- fallow-id: <id> -->`; `<`, `>`, and `--` are reserved by
/// the HTML comment grammar, and whitespace would split the id when the
/// reader scans for it.
fn sanitize_marker_segment(value: &str) -> String {
    value
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' || ch == '.' {
                ch
            } else {
                '-'
            }
        })
        .collect::<String>()
        .trim_matches('-')
        .to_owned()
}

pub(crate) fn print_pr_comment_from_codeclimate_findings(
    command: &str,
    provider: Provider,
    codeclimate: &[CodeClimateFinding],
    conclusion: Option<PrDecisionConclusion>,
    status: PrCommentStatus<'_>,
) -> ExitCode {
    print_pr_comment_with_mutation(command, provider, codeclimate, conclusion, status, None)
}

/// [`print_pr_comment_from_codeclimate_findings`] with the mutation evidence of
/// a saved render. The survivors come after the analysis findings, so the
/// decision annotations list them after the analysis findings, inside the
/// same cap.
pub(crate) fn print_pr_comment_with_mutation(
    command: &str,
    provider: Provider,
    codeclimate: &[CodeClimateFinding],
    conclusion: Option<PrDecisionConclusion>,
    status: PrCommentStatus<'_>,
    mutation: Option<MutationSurface<'_>>,
) -> ExitCode {
    let summary_findings = |findings: &[CodeClimateFinding]| {
        rebase_finding_paths(super::diff_filter::filter_findings_for_summary(
            findings_from_codeclimate_findings(findings),
        ))
    };
    let mut findings = summary_findings(codeclimate);
    super::review::apply_audit_gate(&mut findings, status.audit_gate);
    if let Some(mutation) = mutation {
        findings.extend(summary_findings(mutation.survivors));
    }
    let has_active = findings
        .iter()
        .any(|finding| !finding.is_ungated_inherited());
    let conclusion = conclusion.unwrap_or_else(|| finding_decision_conclusion(!has_active));
    print_pr_comment_from_ci_findings(
        command,
        provider,
        &findings,
        conclusion,
        status,
        mutation.map(|mutation| mutation.view),
    )
}

fn rebase_finding_paths(mut findings: Vec<CiFinding>) -> Vec<CiFinding> {
    let prefix = crate::report::github::report_prefix();
    if !prefix.is_empty() {
        for finding in &mut findings {
            finding.path = fallow_output::apply_path_prefix(prefix, &finding.path);
        }
    }
    findings
}

fn print_pr_comment_from_ci_findings(
    command: &str,
    provider: Provider,
    findings: &[CiFinding],
    conclusion: PrDecisionConclusion,
    status: PrCommentStatus<'_>,
    mutation: Option<&MutationCiView>,
) -> ExitCode {
    let status = if crate::requests::run_incomplete() {
        PrCommentStatus {
            evidence: RunEvidence::Incomplete,
            ..status
        }
    } else {
        status
    };
    let layout = pr_comment_layout_from_env();
    let body = render_pr_comment_with_mutation(
        command,
        provider,
        findings,
        Some(conclusion),
        status,
        mutation,
    );
    let active_count = findings
        .iter()
        .filter(|finding| !finding.is_ungated_inherited())
        .count();
    let truncation = fallow_output::pr_comment_truncation(&pr_comment_render_input(
        command, provider, findings, None, None, layout,
    ));
    let envelope = PrCommentEnvelope {
        marker_id: sticky_marker_id(),
        body,
        // A failed enforced gate makes the run not clean even when the diff
        // filter drops every finding, so the post plan creates a first
        // comment that says the gate failed. Ungated inherited findings do not
        // make a passing new-only audit unclean.
        is_clean: active_count == 0
            && heading_conclusion(Some(conclusion), status.gates)
                == Some(PrDecisionConclusion::Success),
        details_url: None,
        check_summary: Some(
            decision_summary_label(check_run_conclusion(
                conclusion,
                status.gates,
                run_evidence(status, mutation),
            ))
            .to_owned(),
        ),
        truncation,
    };
    let decision = build_finding_decision_surface(
        (command, provider),
        findings,
        &envelope,
        conclusion,
        status,
        mutation,
    );
    let details = build_pr_details_artifact(command, findings);
    write_pr_comment_envelope_sidecar(&envelope);
    write_pr_decision_sidecar(&decision);
    write_pr_details_sidecar(&details);
    outln!("{}", envelope.body());
    ExitCode::SUCCESS
}

#[must_use]
fn build_finding_decision_surface(
    (command, provider): (&str, Provider),
    findings: &[CiFinding],
    envelope: &PrCommentEnvelope,
    conclusion: PrDecisionConclusion,
    status: PrCommentStatus<'_>,
    mutation: Option<&MutationCiView>,
) -> PrDecisionSurface {
    // The command row stays first. `--split-gates` posts it as its own status,
    // so it states missing evidence when no gate row states a failure. A gate
    // row never makes the surface `Failure`: that would turn an advisory
    // check into a merge blocker for every consumer with a required check.
    let evidence = run_evidence(status, mutation);
    let heading = heading_conclusion(Some(conclusion), status.gates);
    let active: Vec<&CiFinding> = findings
        .iter()
        .filter(|finding| !finding.is_ungated_inherited())
        .collect();
    let has_inherited = active.len() < findings.len();
    let mut gates = vec![PrDecisionGate {
        id: command.to_owned(),
        label: command_title(command).to_owned(),
        status: if heading == Some(PrDecisionConclusion::Failure) {
            conclusion
        } else {
            check_run_conclusion(conclusion, status.gates, evidence)
        },
        observed: count_label(active.len(), "finding", "findings"),
        threshold: None,
        scope: "new code".to_owned(),
    }];
    gates.extend(mutation.map(mutation_decision_row));
    gates.extend(status.gates.iter().cloned());
    let verdict = evidence
        .title()
        .filter(|_| heading == Some(PrDecisionConclusion::Success))
        .map_or_else(
            || {
                fallow_output::pr_verdict_title_for_command(
                    command,
                    findings,
                    heading.map(review_conclusion),
                )
            },
            str::to_owned,
        );
    let failed = heading == Some(PrDecisionConclusion::Failure);
    let cap_at_warning = command == "audit" && conclusion != PrDecisionConclusion::Failure;
    let summary_markdown = decision_summary_markdown(
        provider,
        active.is_empty(),
        has_inherited,
        failed,
        &gates,
        status.message,
    );
    PrDecisionSurface {
        schema: PR_DECISION_SCHEMA.to_owned(),
        title: verdict,
        conclusion: check_run_conclusion(conclusion, status.gates, evidence),
        gates,
        annotations: active
            .iter()
            .take(max_comments())
            .map(|finding| decision_annotation_from_finding(finding, cap_at_warning))
            .collect(),
        details: PrDecisionDetails {
            summary_markdown,
            full_report_path: None,
            details_url: envelope.details_url.clone(),
        },
    }
}

/// Gate outcome for the PR decision surface, which `ci_check_run` maps
/// straight onto the GitHub check-run `conclusion`. Findings alone stay
/// `Neutral` here on purpose: promoting them to `Failure` would turn an
/// advisory check into a merge blocker for every consumer with a required
/// check. The sticky comment's verdict line answers a different question
/// (how severe are the findings), so the two intentionally differ.
fn finding_decision_conclusion(is_clean: bool) -> PrDecisionConclusion {
    if is_clean {
        PrDecisionConclusion::Success
    } else {
        PrDecisionConclusion::Neutral
    }
}

fn decision_summary_label(conclusion: PrDecisionConclusion) -> &'static str {
    match conclusion {
        PrDecisionConclusion::Success => "pass",
        PrDecisionConclusion::Failure => "fail",
        PrDecisionConclusion::Neutral => "warn",
        PrDecisionConclusion::Skipped => "skipped",
    }
}

/// The status column of the check run summary. `Neutral` is a gate that
/// failed or warned without failing the check.
const fn gate_status_word(status: PrDecisionConclusion) -> &'static str {
    match status {
        PrDecisionConclusion::Success => "passed",
        PrDecisionConclusion::Failure => "failed",
        PrDecisionConclusion::Neutral => "needs review",
        PrDecisionConclusion::Skipped => "skipped",
    }
}

fn capitalize(text: &str) -> String {
    let mut chars = text.chars();
    chars.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(chars).collect()
    })
}

/// The check run summary: the status note and one row per decision gate. The
/// verdict is the title of the check run, so the summary does not repeat it.
fn decision_summary_markdown(
    provider: Provider,
    no_active_findings: bool,
    has_inherited_findings: bool,
    failed: bool,
    gates: &[PrDecisionGate],
    status_message: Option<&str>,
) -> String {
    // The check run shows the verdict as its title, so the summary starts
    // with what the title cannot hold.
    let mut out = String::new();
    let noun = match provider {
        Provider::Github => "pull request",
        Provider::Gitlab => "merge request",
    };
    if no_active_findings {
        if has_inherited_findings && failed {
            let _ = write!(out, "no new findings shown for this {noun}.");
        } else if has_inherited_findings {
            let _ = write!(out, "no new findings for this {noun}.");
        } else {
            let _ = write!(out, "no findings for this {noun}.");
        }
    }
    if let Some(message) = status_message.filter(|message| !message.trim().is_empty()) {
        if !out.is_empty() {
            out.push_str("\n\n");
        }
        out.push_str("> ");
        out.push_str(message.trim());
    }
    if !gates.is_empty() {
        if !out.is_empty() {
            out.push_str("\n\n");
        }
        out.push_str("| Check | Status | Result |\n| --- | --- | --- |");
        for gate in gates {
            let _ = write!(
                out,
                "\n| {} | {} | {} |",
                fallow_output::markdown_table_text(&capitalize(&gate.label)),
                gate_status_word(gate.status),
                fallow_output::markdown_table_text(&gate.observed),
            );
        }
    }
    out.push_str("\n\nThe sticky comment lists each finding.");
    out
}

#[must_use]
fn build_pr_details_artifact(command: &str, findings: &[CiFinding]) -> PrDetailsArtifact {
    let (inherited, active): (Vec<&CiFinding>, Vec<&CiFinding>) = findings
        .iter()
        .partition(|finding| finding.is_ungated_inherited());
    let mut sections = vec![PrDetailsSection {
        id: "findings".to_owned(),
        title: "Findings".to_owned(),
        rows: active
            .iter()
            .map(|finding| pr_details_row_from_finding(finding))
            .collect(),
    }];
    if !inherited.is_empty() {
        sections.push(PrDetailsSection {
            id: "inherited".to_owned(),
            title: "Inherited (not gated)".to_owned(),
            rows: inherited
                .iter()
                .map(|finding| pr_details_row_from_finding(finding))
                .collect(),
        });
    }
    PrDetailsArtifact {
        schema: PR_DETAILS_SCHEMA.to_owned(),
        title: format!("Fallow {}", command_title(command)),
        sections,
    }
}

fn pr_details_row_from_finding(finding: &CiFinding) -> PrDetailsRow {
    PrDetailsRow {
        location: format!("{}:{}", finding.path, finding.line),
        rule: finding.rule_id.clone(),
        description: finding.description.clone(),
        fix: super::suggestion::fix_intent(finding).map(str::to_owned),
        fingerprint: (!finding.fingerprint.trim().is_empty()).then(|| finding.fingerprint.clone()),
    }
}

#[must_use]
fn decision_annotation_from_finding(
    finding: &CiFinding,
    cap_at_warning: bool,
) -> PrDecisionAnnotation {
    let raw_level = decision_level_from_severity(&finding.severity);
    let non_gating = matches!(
        finding.audit.and_then(|audit| audit.gate),
        Some(
            fallow_output::AuditReviewGate::NotGatedWorsenedWarn
                | fallow_output::AuditReviewGate::NotGatedWorsenedOff
                | fallow_output::AuditReviewGate::NotGatedTestFile
        )
    );
    let level = if (cap_at_warning || non_gating) && raw_level == PrDecisionAnnotationLevel::Failure
    {
        PrDecisionAnnotationLevel::Warning
    } else {
        raw_level
    };
    PrDecisionAnnotation {
        path: finding.path.clone(),
        line: u32::try_from(finding.line).unwrap_or(u32::MAX),
        level,
        title: finding.rule_id.clone(),
        message: fallow_output::unwrap_code_spans(&finding.description),
        raw_details: super::suggestion::fix_intent(finding).map(str::to_owned),
    }
}

fn decision_level_from_severity(severity: &str) -> PrDecisionAnnotationLevel {
    match severity {
        "blocker" | "critical" | "major" => PrDecisionAnnotationLevel::Failure,
        "minor" => PrDecisionAnnotationLevel::Warning,
        _ => PrDecisionAnnotationLevel::Notice,
    }
}

fn count_label(count: usize, singular: &str, plural: &str) -> String {
    let noun = if count == 1 { singular } else { plural };
    format!("{count} {noun}")
}

const ENVELOPE_FILE_VAR: &str = "FALLOW_PR_COMMENT_ENVELOPE_FILE";
const DECISION_FILE_VAR: &str = "FALLOW_PR_DECISION_FILE";
const DETAILS_FILE_VAR: &str = "FALLOW_PR_DETAILS_FILE";

/// The sidecar files that the environment requests, each with its variable.
pub(crate) fn requested_sidecars() -> impl Iterator<Item = (&'static str, std::path::PathBuf)> {
    [ENVELOPE_FILE_VAR, DECISION_FILE_VAR, DETAILS_FILE_VAR]
        .into_iter()
        .filter_map(|var| Some((var, sidecar_path(var)?.into())))
}

fn sidecar_path(var: &str) -> Option<String> {
    std::env::var(var)
        .ok()
        .filter(|path| !path.trim().is_empty())
}

fn write_pr_comment_envelope_sidecar(envelope: &PrCommentEnvelope) {
    write_sidecar(ENVELOPE_FILE_VAR, "PR comment envelope", envelope);
}

fn write_pr_decision_sidecar(surface: &PrDecisionSurface) {
    write_sidecar(DECISION_FILE_VAR, "PR decision", surface);
}

fn write_pr_details_sidecar(artifact: &PrDetailsArtifact) {
    write_sidecar(DETAILS_FILE_VAR, "PR details", artifact);
}

/// Write `value` as JSON to the path in the environment variable `var`, when
/// it is set and not empty. The write goes through the same check as
/// `--output-file`, so a sidecar path that resolves outside the allowed
/// directories, for example through a symlink in the checkout, is not
/// written.
///
/// A failed write keeps the old file and gives the run exit code 2. The
/// comment still prints. A reader that closes its pipe early keeps the exit
/// code, as on stdout.
fn write_sidecar(var: &str, label: &str, value: &impl serde::Serialize) {
    let Some(path) = sidecar_path(var) else {
        return;
    };
    let result = serde_json::to_string_pretty(value)
        .map_err(std::io::Error::from)
        .and_then(|json| {
            fallow_engine::write_guard::replace_file(
                std::path::Path::new(&path),
                json.as_bytes(),
                fallow_engine::write_guard::WriteTarget::Path,
            )
            .map_err(std::io::Error::from)
        });
    match result {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::BrokenPipe => {
            write_stderr_line(format_args!(
                "Warning: failed to write {label} '{path}': {e}"
            ));
        }
        Err(e) => {
            // Stderr can go to a file on the same full disk.
            write_stderr_line(format_args!("Error: failed to write {label} '{path}': {e}"));
            crate::requests::unwritten_report_file();
        }
    }
}

/// Translate a gate conclusion into the review/check vocabulary. The review
/// envelope and the sticky comment renderer both use it, so both surfaces
/// phrase one gate outcome the same way.
pub(crate) const fn review_conclusion(
    conclusion: PrDecisionConclusion,
) -> fallow_output::ReviewCheckConclusion {
    match conclusion {
        PrDecisionConclusion::Success => fallow_output::ReviewCheckConclusion::Success,
        PrDecisionConclusion::Failure => fallow_output::ReviewCheckConclusion::Failure,
        PrDecisionConclusion::Neutral | PrDecisionConclusion::Skipped => {
            fallow_output::ReviewCheckConclusion::Neutral
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fallow_output::{
        CodeClimateFindingKind, CodeClimateLines, CodeClimateLocation, CodeClimateSeverity,
    };

    #[test]
    fn typed_codeclimate_findings_extract_like_json_codeclimate() {
        let severities = [
            (CodeClimateSeverity::Info, "info"),
            (CodeClimateSeverity::Minor, "minor"),
            (CodeClimateSeverity::Major, "major"),
            (CodeClimateSeverity::Critical, "critical"),
            (CodeClimateSeverity::Blocker, "blocker"),
        ];
        let typed = severities
            .iter()
            .enumerate()
            .map(|(index, (severity, _))| CodeClimateFinding {
                kind: CodeClimateFindingKind::Finding,
                check_name: format!("fallow/rule-{index}"),
                description: format!("Finding {index}"),
                categories: vec!["Complexity".to_owned()],
                severity: *severity,
                fingerprint: format!("fp-{index}"),
                location: CodeClimateLocation {
                    path: format!("src/{index}.ts"),
                    lines: CodeClimateLines {
                        begin: u32::try_from(index + 1).expect("small fixture index"),
                        end: None,
                    },
                },
                other_locations: Vec::new(),
                owner: None,
                group: None,
                audit: None,
            })
            .collect::<Vec<_>>();
        let value = serde_json::to_value(&typed).expect("typed fixture serializes");

        assert_eq!(
            findings_from_codeclimate_findings(&typed),
            findings_from_codeclimate(&value)
        );
        let typed_labels = findings_from_codeclimate_findings(&typed)
            .into_iter()
            .map(|finding| finding.severity)
            .collect::<Vec<_>>();
        let expected_labels = severities
            .iter()
            .map(|(_, label)| (*label).to_owned())
            .collect::<Vec<_>>();
        assert_eq!(typed_labels, expected_labels);
    }

    #[test]
    fn sticky_marker_id_default_when_nothing_set() {
        let body = render_pr_comment("check", Provider::Github, &[], None);
        assert!(body.contains("<!-- fallow-id: fallow-results"));
        assert!(body.contains("no findings for this pull request."));
    }

    #[test]
    fn short_hex_hash_is_deterministic_and_six_chars() {
        let a = short_hex_hash("api,worker");
        assert_eq!(a.len(), 6);
        assert_eq!(a, short_hex_hash("api,worker"));
        assert_ne!(a, short_hex_hash("admin,web"));
    }

    #[test]
    fn sanitize_marker_segment_collapses_unsafe_chars_to_dashes() {
        assert_eq!(sanitize_marker_segment("@fallow/runtime"), "fallow-runtime");
        assert_eq!(
            sanitize_marker_segment("packages/web ui"),
            "packages-web-ui"
        );
        assert_eq!(sanitize_marker_segment("plain"), "plain");
        assert_eq!(
            sanitize_marker_segment("--leading-trailing--"),
            "leading-trailing"
        );
    }

    #[test]
    fn is_project_level_rule_covers_config_anchored_dependency_findings() {
        for rule_id in fallow_output::PROJECT_LEVEL_RULE_IDS {
            assert!(
                is_project_level_rule(rule_id),
                "{rule_id} must be project-level"
            );
        }
        for rule_id in [
            "fallow/unused-file",
            "fallow/unused-export",
            "fallow/unused-type",
            "fallow/unused-enum-member",
            "fallow/unused-class-member",
            "fallow/unused-namespace-member",
            "fallow/unused-protected-class-member",
            "fallow/namespace-escape",
            "fallow/test-only-export",
            "fallow/test-only-file",
            "fallow/unconsumed-workspace-export",
            "fallow/unused-package-import",
            "fallow/missing-package-target",
            "fallow/low-signal-test",
            "fallow/missing-unique-constraint",
            "fallow/unused-store-member",
            "fallow/unresolved-import",
            "fallow/unlisted-dependency",
            "fallow/unlisted-binary",
            "fallow/duplicate-export",
            "fallow/circular-dependency",
            "fallow/re-export-cycle",
            "fallow/package-cycle",
            "fallow/boundary-violation",
            "fallow/stale-suppression",
            "fallow/private-type-leak",
            "fallow/high-cyclomatic-complexity",
            "fallow/high-crap-score",
        ] {
            assert!(
                !is_project_level_rule(rule_id),
                "{rule_id} must NOT be project-level"
            );
        }
    }

    #[test]
    fn decision_surface_preserves_blocking_conclusion_for_finding_output() {
        let findings = [CiFinding {
            path: "src/app.ts".to_owned(),
            line: 12,
            end_line: None,
            other_locations: Vec::new(),
            rule_id: "fallow/high-crap-score".to_owned(),
            description: "Function is hard to safely change.".to_owned(),
            severity: "minor".to_owned(),
            fingerprint: "abc".to_owned(),
            audit: None,
        }];
        let envelope = PrCommentEnvelope {
            marker_id: "fallow-results".to_owned(),
            body: "body".to_owned(),
            is_clean: false,
            details_url: None,
            check_summary: Some("fail".to_owned()),
            truncation: PrCommentTruncation {
                truncated: false,
                shown_findings: 1,
                total_findings: 1,
            },
        };

        let decision = build_finding_decision_surface(
            ("audit", Provider::Github),
            &findings,
            &envelope,
            PrDecisionConclusion::Failure,
            PrCommentStatus {
                message: Some(crate::report::ci::TYPE_AWARE_INCOMPLETE_MESSAGE),
                gates: &[],
                config_patterns: &[],
                ..PrCommentStatus::default()
            },
            None,
        );

        assert_eq!(decision.conclusion, PrDecisionConclusion::Failure);
        assert_eq!(decision.gates[0].status, PrDecisionConclusion::Failure);
        assert!(decision.details.summary_markdown.contains("incomplete"));
        assert!(
            decision.title.starts_with("Quality gate failed"),
            "{}",
            decision.title
        );
        assert!(
            !decision
                .details
                .summary_markdown
                .contains("Quality gate failed"),
            "the summary does not repeat the title: {}",
            decision.details.summary_markdown
        );
    }

    /// A gate row lands after the command row. A failed gate without a finding
    /// makes the check run `Neutral`: `Success` contradicts the failed job, and
    /// `Failure` makes an advisory check a merge blocker.
    #[test]
    fn a_failed_gate_without_findings_makes_the_check_run_neutral() {
        let envelope = PrCommentEnvelope {
            marker_id: "fallow-results".to_owned(),
            body: "body".to_owned(),
            is_clean: true,
            details_url: None,
            check_summary: Some("pass".to_owned()),
            truncation: PrCommentTruncation {
                truncated: false,
                shown_findings: 0,
                total_findings: 0,
            },
        };
        let gates = [PrDecisionGate {
            id: "stale-baseline".to_owned(),
            label: "Stale baseline".to_owned(),
            status: PrDecisionConclusion::Failure,
            observed: "fail".to_owned(),
            threshold: None,
            scope: "this run".to_owned(),
        }];

        let decision = build_finding_decision_surface(
            ("dead-code", Provider::Github),
            &[],
            &envelope,
            PrDecisionConclusion::Success,
            PrCommentStatus {
                message: None,
                gates: &gates,
                config_patterns: &[],
                ..PrCommentStatus::default()
            },
            None,
        );

        assert_eq!(decision.conclusion, PrDecisionConclusion::Neutral);
        assert_eq!(decision.title, "Quality gate failed");
        assert_eq!(decision.gates[0].id, "dead-code");
        assert_eq!(decision.gates[1].id, "stale-baseline");
        assert_eq!(decision.gates[1].scope, "this run");
    }

    #[test]
    fn a_run_without_evidence_does_not_pass_the_check_run() {
        let envelope = PrCommentEnvelope {
            marker_id: "fallow-results".to_owned(),
            body: "body".to_owned(),
            is_clean: true,
            details_url: None,
            check_summary: None,
            truncation: PrCommentTruncation {
                truncated: false,
                shown_findings: 0,
                total_findings: 0,
            },
        };
        let verdict_gate = |status| {
            [PrDecisionGate {
                id: "audit-verdict".to_owned(),
                ..gate_row(status)
            }]
        };
        let decide = |conclusion, gates: &[PrDecisionGate], evidence| {
            let decision = build_finding_decision_surface(
                ("audit", Provider::Github),
                &[],
                &envelope,
                conclusion,
                PrCommentStatus {
                    gates,
                    evidence,
                    ..PrCommentStatus::default()
                },
                None,
            );
            (
                decision.conclusion,
                decision.gates[0].status,
                decision.title,
            )
        };
        use PrDecisionConclusion::{Failure, Neutral, Skipped, Success};
        use RunEvidence::{Complete, NoChange};
        let no_change = (Neutral, Neutral, "No change checked".to_owned());
        let unjudged = RunEvidence::of_run(false, 2);

        assert_eq!(decide(Success, &verdict_gate(Success), NoChange), no_change);
        assert_eq!(decide(Success, &verdict_gate(Skipped), Complete), no_change);
        assert_eq!(
            decide(Success, &verdict_gate(Success), unjudged),
            (Neutral, Neutral, "Quality gate not complete".to_owned())
        );
        assert_eq!(
            decide(
                Success,
                &verdict_gate(Failure),
                RunEvidence::of_run(false, 1)
            ),
            (Neutral, Success, "Quality gate failed".to_owned())
        );
        assert_eq!(
            decide(Success, &verdict_gate(Success), Complete),
            (Success, Success, "Quality gate passed".to_owned())
        );
        assert_eq!(
            decide(Failure, &verdict_gate(Skipped), NoChange),
            (Failure, Failure, "Quality gate failed".to_owned())
        );
    }

    fn gate_row(status: PrDecisionConclusion) -> PrDecisionGate {
        PrDecisionGate {
            id: "error-severity-findings".to_owned(),
            label: "Error-severity findings".to_owned(),
            status,
            observed: "1".to_owned(),
            threshold: None,
            scope: "this run".to_owned(),
        }
    }

    #[test]
    fn a_failed_enforced_gate_sets_the_heading_without_a_surviving_finding() {
        let findings: Vec<CiFinding> = Vec::new();
        let gates = [gate_row(PrDecisionConclusion::Failure)];
        let body = render_pr_comment_with_mutation(
            "dead-code",
            Provider::Github,
            &findings,
            Some(PrDecisionConclusion::Success),
            PrCommentStatus {
                message: None,
                gates: &gates,
                config_patterns: &[],
                ..PrCommentStatus::default()
            },
            None,
        );
        assert!(body.contains("### Quality gate failed"), "{body}");
        assert!(
            body.contains("no findings for this pull request."),
            "{body}"
        );
    }

    #[test]
    fn an_unenforced_gate_failure_leaves_the_heading_alone() {
        let findings: Vec<CiFinding> = Vec::new();
        let gates = [gate_row(PrDecisionConclusion::Neutral)];
        let body = render_pr_comment_with_mutation(
            "dead-code",
            Provider::Github,
            &findings,
            None,
            PrCommentStatus {
                message: None,
                gates: &gates,
                config_patterns: &[],
                ..PrCommentStatus::default()
            },
            None,
        );
        assert!(body.contains("### Quality gate passed"), "{body}");
    }

    #[test]
    fn a_body_without_a_note_is_the_bare_render() {
        let findings: Vec<CiFinding> = Vec::new();
        assert_eq!(
            render_pr_comment_with_status_note(
                "check",
                Provider::Github,
                &findings,
                None,
                &[],
                None
            ),
            render_pr_comment("check", Provider::Github, &findings, None)
        );
    }

    #[test]
    fn unmatched_config_patterns_follow_the_findings_and_precede_the_footer() {
        let findings: Vec<CiFinding> = Vec::new();
        let root = std::path::Path::new("/project");
        let patterns = [fallow_config::WorkspaceDiagnostic::new(
            root,
            root.to_path_buf(),
            fallow_config::WorkspaceDiagnosticKind::IgnoreDependenciesGlobUnmatched {
                pattern: "@typo/*".to_owned(),
            },
        )];
        let body = render_pr_comment_with_status_note(
            "check",
            Provider::Github,
            &findings,
            None,
            &patterns,
            Some("Gates: passed."),
        );
        let section = body.find("## Unmatched config patterns").expect("section");
        let footer = body.find("Generated by fallow.").expect("footer");
        let note = body.find("> Gates").expect("note");
        assert!(note < section && section < footer, "{body}");
        assert!(
            body.contains("- `ignoreDependencies`: `@typo/*` matched nothing in this run"),
            "{body}"
        );
    }

    fn mutation_view() -> fallow_output::MutationCiView {
        fallow_output::MutationCiView {
            scope: Some(fallow_output::MutationScopeKind::Changed),
            counts: fallow_output::MutationStatusCounts {
                total: 16,
                killed: 10,
                survived: 6,
                ..fallow_output::MutationStatusCounts::default()
            },
            score: Some(0.625),
            ..fallow_output::MutationCiView::new(fallow_output::MutationCiState::Ran)
        }
    }

    fn clean_envelope() -> PrCommentEnvelope {
        PrCommentEnvelope {
            marker_id: "fallow-results".to_owned(),
            body: "body".to_owned(),
            is_clean: true,
            details_url: None,
            check_summary: Some("pass".to_owned()),
            truncation: PrCommentTruncation {
                truncated: false,
                shown_findings: 0,
                total_findings: 0,
            },
        }
    }

    #[test]
    fn a_body_without_mutation_evidence_is_the_status_note_render() {
        let findings: Vec<CiFinding> = Vec::new();
        assert_eq!(
            render_pr_comment_with_mutation(
                "check",
                Provider::Github,
                &findings,
                None,
                PrCommentStatus {
                    message: Some("Gates: passed."),
                    gates: &[],
                    config_patterns: &[],
                    ..PrCommentStatus::default()
                },
                None,
            ),
            render_pr_comment_with_status_note(
                "check",
                Provider::Github,
                &findings,
                None,
                &[],
                Some("Gates: passed.")
            )
        );
    }

    #[test]
    fn the_mutation_section_precedes_the_config_patterns_and_the_footer() {
        let findings: Vec<CiFinding> = Vec::new();
        let root = std::path::Path::new("/project");
        let patterns = [fallow_config::WorkspaceDiagnostic::new(
            root,
            root.to_path_buf(),
            fallow_config::WorkspaceDiagnosticKind::IgnoreDependenciesGlobUnmatched {
                pattern: "@typo/*".to_owned(),
            },
        )];
        let view = mutation_view();
        let body = render_pr_comment_with_mutation(
            "check",
            Provider::Github,
            &findings,
            None,
            PrCommentStatus {
                message: None,
                gates: &[],
                config_patterns: &patterns,
                ..PrCommentStatus::default()
            },
            Some(&view),
        );
        let mutation = body.find("#### Mutation testing").expect("section");
        let patterns = body.find("## Unmatched config patterns").expect("patterns");
        let footer = body.find("Generated by fallow.").expect("footer");
        assert!(mutation < patterns && patterns < footer, "{body}");
        assert!(body.contains("**6 mutants survived.**"), "{body}");
        assert!(
            body.contains("#### Mutation testing\n\n"),
            "the section keeps its own paragraphs: {body}"
        );
    }

    #[test]
    fn the_mutation_row_follows_the_command_row_and_precedes_the_gate_rows() {
        let gates = [PrDecisionGate {
            id: "mutation-min-score".to_owned(),
            label: "Mutation score".to_owned(),
            status: PrDecisionConclusion::Failure,
            observed: "62.5".to_owned(),
            threshold: Some("80".to_owned()),
            scope: "this run".to_owned(),
        }];
        let view = mutation_view();
        let decision = build_finding_decision_surface(
            ("dead-code", Provider::Github),
            &[],
            &clean_envelope(),
            PrDecisionConclusion::Success,
            PrCommentStatus {
                message: None,
                gates: &gates,
                config_patterns: &[],
                ..PrCommentStatus::default()
            },
            Some(&view),
        );

        let ids: Vec<&str> = decision.gates.iter().map(|gate| gate.id.as_str()).collect();
        assert_eq!(ids, ["dead-code", "mutation", "mutation-min-score"]);
        assert_eq!(
            decision.gates[1],
            fallow_output::mutation_decision_row(&view)
        );
        assert_eq!(
            decision.conclusion,
            PrDecisionConclusion::Neutral,
            "a failed mutation gate fails the job, so the check run is not a success"
        );
    }

    #[test]
    fn a_decision_without_mutation_evidence_has_no_mutation_row() {
        let decision = build_finding_decision_surface(
            ("dead-code", Provider::Github),
            &[],
            &clean_envelope(),
            PrDecisionConclusion::Success,
            PrCommentStatus {
                message: None,
                gates: &[],
                config_patterns: &[],
                ..PrCommentStatus::default()
            },
            None,
        );
        assert_eq!(decision.gates.len(), 1);
    }

    #[test]
    fn the_trailing_section_joins_the_parts_with_one_blank_line() {
        assert_eq!(compose_trailing_section(None, None), None);
        assert_eq!(
            compose_trailing_section(None, Some("\n## Patterns".to_owned())).as_deref(),
            Some("\n## Patterns"),
            "the config section alone passes through unchanged"
        );
        assert_eq!(
            compose_trailing_section(Some("#### Mutation testing".to_owned()), None).as_deref(),
            Some("#### Mutation testing")
        );
        assert_eq!(
            compose_trailing_section(
                Some("#### Mutation testing\n".to_owned()),
                Some("\n## Patterns".to_owned())
            )
            .as_deref(),
            Some("#### Mutation testing\n\n## Patterns")
        );
    }

    #[test]
    fn project_level_rule_ids_each_register_in_explain_registry() {
        for rule_id in fallow_output::PROJECT_LEVEL_RULE_IDS {
            assert!(
                crate::explain::rule_by_id(rule_id).is_some(),
                "{rule_id} listed in PROJECT_LEVEL_RULE_IDS but not in explain registry"
            );
        }
    }
}
