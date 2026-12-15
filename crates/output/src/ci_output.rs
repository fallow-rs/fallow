//! Shared CI comment output contracts for CLI and programmatic consumers.

use std::borrow::Cow;
use std::fmt::Write as _;

use crate::json_paths::uri_to_path;
use crate::markdown_prose::{markdown_code_span, markdown_table_code_span, markdown_table_prose};
use crate::review_envelopes::{default_marker_regex, default_marker_regex_flags};
use crate::{
    CodeClimateIssue, CodeClimateSeverity, DiffIndex, GitHubReviewComment, GitHubReviewSide,
    GitLabReviewComment, GitLabReviewPosition, GitLabReviewPositionType, ReviewCheckConclusion,
    ReviewComment, ReviewEnvelopeEvent, ReviewEnvelopeMeta, ReviewEnvelopeOutput,
    ReviewEnvelopeSchema, ReviewEnvelopeSummary, ReviewId, ReviewProvider, review_id_marker,
};
use serde_json::Value;

/// Supported CI review providers for generated comments.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CiProvider {
    /// GitHub pull requests and check runs.
    Github,
    /// GitLab merge requests and discussions.
    Gitlab,
}

impl CiProvider {
    /// Display name of the provider ("GitHub" / "GitLab").
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Github => "GitHub",
            Self::Gitlab => "GitLab",
        }
    }
}

/// Prefix prepended to a rendered path so CI platforms, which address files
/// from the repository root, can find it. Empty when the analysis root already
/// is the repository root.
///
/// This is presentation only. Nothing looks a path up in a diff after it has
/// been prefixed: matching happens on analysis-root-relative paths, which is
/// the namespace `DiffIndex::key_for_root_relative` translates from.
#[must_use]
pub fn apply_path_prefix(prefix: &str, path: &str) -> String {
    if prefix.is_empty() {
        return path.to_owned();
    }
    let mut segments: Vec<&str> = prefix.split('/').filter(|s| !s.is_empty()).collect();
    let mut rest = path;
    // A diff-risk finding on a Fallow config file in a parent directory of
    // the analysis root has a `../` path. The prefix absorbs each `../`, so
    // the result is a plain repository-relative path.
    while let Some(after) = rest.strip_prefix("../") {
        if segments.pop().is_none() {
            return format!("{prefix}/{path}");
        }
        rest = after;
    }
    segments.push(rest);
    segments.join("/")
}

/// Normalized CodeClimate issue used by CI comment renderers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CiIssue {
    /// Fallow rule identifier, taken from the CodeClimate `check_name`.
    pub rule_id: String,
    /// Human-readable finding description.
    pub description: String,
    /// CodeClimate severity string, e.g. `minor` or `major`.
    pub severity: String,
    /// File path relative to the analysed root.
    pub path: String,
    /// 1-based line of the finding.
    pub line: u64,
    /// Inclusive 1-based end line for range findings.
    pub end_line: Option<u64>,
    /// Other source ranges that provide evidence for this finding.
    pub other_locations: Vec<CiLocation>,
    /// Stable finding fingerprint used for comment identity.
    pub fingerprint: String,
    /// The fingerprint an older Fallow release gave this finding, when it is
    /// different from `fingerprint`. Review comments carry it for one
    /// release, so a thread with the older marker still matches.
    pub legacy_fingerprint: Option<String>,
    /// Audit facts that the inline review comment shows after the severity.
    /// `None` outside an audit with a base snapshot.
    pub audit: Option<crate::AuditReviewContext>,
}

impl CiIssue {
    /// Whether this finding is inherited from the base snapshot and excluded
    /// from the audit verdict by `--gate new-only`.
    #[must_use]
    pub const fn is_ungated_inherited(&self) -> bool {
        matches!(
            self.audit,
            Some(crate::AuditReviewContext {
                attribution: crate::AuditFindingAttribution::Inherited,
                gate: Some(
                    crate::AuditReviewGate::NotGatedNewOnly
                        | crate::AuditReviewGate::NotGatedTestFile
                ),
                ..
            })
        )
    }
}

/// Source range attached to a normalized CI finding as supporting evidence.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct CiLocation {
    /// File path relative to the analysed root.
    pub path: String,
    /// Inclusive 1-based start line.
    pub line: u64,
    /// Inclusive 1-based end line.
    pub end_line: u64,
}

/// Inputs for rendering a sticky PR/MR summary comment.
pub struct PrCommentRenderInput<'a> {
    /// Fallow command the comment reports on, e.g. `audit`.
    pub command: &'a str,
    /// CI provider whose comment conventions apply.
    pub provider: CiProvider,
    /// Findings to summarize in location order.
    pub issues: &'a [CiIssue],
    /// Identity token embedded so reruns update the same sticky comment.
    pub marker_id: String,
    /// Maximum findings rendered in the comment body.
    pub max_comments: usize,
    /// Maps a rule id to its display category label.
    pub category_for_rule: &'a dyn Fn(&str) -> &'static str,
    /// Maps a rule id to the URL of its docs page, when the rule has one.
    pub docs_url_for_rule: &'a dyn Fn(&str) -> Option<String>,
    /// A Markdown section after the findings and before the footer. The CLI
    /// uses it for the mutation section and the unmatched config patterns.
    pub trailing_section: Option<&'a str>,
    /// The run status (gate outcomes, baseline advisory, requests that did not
    /// apply), rendered as a quote under the verdict.
    pub status_note: Option<&'a str>,
    /// Which parts of the comment to render.
    pub layout: crate::PrCommentLayout,
}

/// GitLab diff refs for a review-envelope position.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReviewGitlabDiffRefs {
    /// Merge-base SHA of the MR diff.
    pub base_sha: String,
    /// First commit SHA of the MR diff.
    pub start_sha: String,
    /// Head commit SHA of the MR diff.
    pub head_sha: String,
}

/// Truncation signals produced while rendering a review envelope.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ReviewEnvelopeTruncation {
    /// A comment body hit [`MAX_COMMENT_BODY_BYTES`] and was truncated.
    pub body: bool,
    /// More findings existed than `max_comments` allowed.
    pub comment_limit: bool,
}

/// Rendered review envelope plus side-channel signals for CLI telemetry.
#[derive(Debug)]
pub struct ReviewEnvelopeRenderResult {
    /// Provider-ready review envelope.
    pub envelope: ReviewEnvelopeOutput,
    /// Truncation signals observed while rendering.
    pub truncation: ReviewEnvelopeTruncation,
}

/// Inputs for rendering a GitHub/GitLab review envelope.
pub struct ReviewEnvelopeRenderInput<'a> {
    /// Fallow command the review reports on.
    pub command: &'a str,
    /// CI provider whose review API shapes the envelope.
    pub provider: CiProvider,
    /// Findings to turn into review comments.
    pub issues: &'a [CiIssue],
    /// Diff index used to keep comments on lines the diff actually added.
    pub diff_index: Option<&'a DiffIndex>,
    /// Prepended to every emitted path after diff lookups have run.
    pub path_prefix: &'a str,
    /// Maximum inline comments to emit.
    pub max_comments: usize,
    /// Required for GitLab positioned discussions; ignored for GitHub.
    pub gitlab_diff_refs: Option<&'a ReviewGitlabDiffRefs>,
    /// Whether to append per-finding guidance blocks to comment bodies.
    pub include_guidance: bool,
    /// Produces a provider-specific suggestion block for a finding, when one
    /// applies.
    pub suggestion_block: &'a dyn Fn(CiProvider, &CiIssue) -> Option<String>,
    /// Produces a guidance block for a finding, when one applies.
    pub guidance_block: &'a dyn Fn(&CiIssue) -> Option<String>,
    /// Maps a rule id to the URL of its docs page, when the rule has one.
    pub docs_url_for_rule: &'a dyn Fn(&str) -> Option<String>,
    /// A Markdown section in the summary body, after the inline-comment line
    /// and before the markers. The CLI uses it for the unmatched config
    /// patterns, as the sticky comment does.
    pub trailing_section: Option<&'a str>,
}

/// Marker prefix appended to every review-comment body.
///
/// Version 3 carries the line-stable fingerprint of dead-code findings.
pub const MARKER_PREFIX_V3: &str = "<!-- fallow-fingerprint:v3: ";

/// Closing of the v3 marker, after the fingerprint string.
pub const MARKER_SUFFIX_V3: &str = " -->";

/// Hard cap on a single review-comment body, matching GitHub's 65 536-char
/// comment limit; bodies at or over it are truncated with a marker suffix.
pub const MAX_COMMENT_BODY_BYTES: usize = 65_536;
const TRUNCATION_SUFFIX: &str = "\n\n<!-- fallow-truncated -->\n> Body truncated by fallow.";

/// Extract normalized CI issues from a raw CodeClimate JSON array in location order.
#[must_use]
pub fn issues_from_codeclimate(value: &Value) -> Vec<CiIssue> {
    let mut issues = value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(issue_from_codeclimate)
        .collect::<Vec<_>>();
    sort_ci_issues(&mut issues);
    issues
}

/// Normalize typed CodeClimate issues into CI issues in location order.
#[must_use]
pub fn issues_from_codeclimate_issues(issues: &[CodeClimateIssue]) -> Vec<CiIssue> {
    let mut issues = issues
        .iter()
        .map(issue_from_codeclimate_issue)
        .collect::<Vec<_>>();
    sort_ci_issues(&mut issues);
    issues
}

fn issue_from_codeclimate(value: &Value) -> Option<CiIssue> {
    let path = uri_to_path(value.pointer("/location/path")?.as_str()?);
    let line = value
        .pointer("/location/lines/begin")
        .and_then(Value::as_u64)
        .unwrap_or(1);
    let end_line = value.pointer("/location/lines/end").and_then(Value::as_u64);
    let mut other_locations = value
        .get("other_locations")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|location| {
            let line = location.pointer("/lines/begin")?.as_u64()?;
            let end_line = location
                .pointer("/lines/end")
                .and_then(Value::as_u64)
                .filter(|end| *end >= line)
                .unwrap_or(line);
            Some(CiLocation {
                path: uri_to_path(location.get("path")?.as_str()?),
                line,
                end_line,
            })
        })
        .collect::<Vec<_>>();
    other_locations.sort();
    Some(CiIssue {
        rule_id: value
            .get("check_name")
            .and_then(Value::as_str)
            .unwrap_or("fallow/finding")
            .to_string(),
        description: value
            .get("description")
            .and_then(Value::as_str)
            .unwrap_or("Fallow finding")
            .to_string(),
        severity: value
            .get("severity")
            .and_then(Value::as_str)
            .unwrap_or("minor")
            .to_string(),
        fingerprint: value
            .get("fingerprint")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        legacy_fingerprint: None,
        audit: None,
        path,
        line,
        end_line,
        other_locations,
    })
}

fn issue_from_codeclimate_issue(issue: &CodeClimateIssue) -> CiIssue {
    let mut other_locations = issue
        .other_locations
        .iter()
        .map(|location| CiLocation {
            path: uri_to_path(&location.path),
            line: u64::from(location.lines.begin),
            end_line: u64::from(
                location
                    .lines
                    .end
                    .filter(|end| *end >= location.lines.begin)
                    .unwrap_or(location.lines.begin),
            ),
        })
        .collect::<Vec<_>>();
    other_locations.sort();
    CiIssue {
        rule_id: issue.check_name.clone(),
        description: issue.description.clone(),
        severity: codeclimate_severity_label(issue.severity).to_owned(),
        path: uri_to_path(&issue.location.path),
        line: u64::from(issue.location.lines.begin),
        end_line: issue.location.lines.end.map(u64::from),
        other_locations,
        fingerprint: issue.fingerprint.clone(),
        legacy_fingerprint: issue.legacy_fingerprint.clone(),
        audit: issue.audit,
    }
}

const fn codeclimate_severity_label(severity: CodeClimateSeverity) -> &'static str {
    match severity {
        CodeClimateSeverity::Info => "info",
        CodeClimateSeverity::Minor => "minor",
        CodeClimateSeverity::Major => "major",
        CodeClimateSeverity::Critical => "critical",
        CodeClimateSeverity::Blocker => "blocker",
    }
}

fn sort_ci_issues(issues: &mut [CiIssue]) {
    issues
        .sort_by(|a, b| (&a.path, a.line, &a.fingerprint).cmp(&(&b.path, b.line, &b.fingerprint)));
}

fn fingerprint_hash(parts: &[&str]) -> String {
    crate::codeclimate_fingerprint_hash(parts)
}

/// Render the sticky summary comment body: identity marker, run verdict,
/// headline count, and per-category findings tables.
///
/// The verdict is derived from the findings' severities. Use
/// [`render_pr_comment_with_verdict`] to fold in a gate conclusion the caller
/// already computed, such as a saved audit verdict.
#[must_use]
pub fn render_pr_comment(input: &PrCommentRenderInput<'_>) -> String {
    render_pr_comment_with_verdict(input, None)
}

/// Render the sticky summary comment body with an explicit gate conclusion.
///
/// For `audit`, an explicit `gate` is authoritative (already folded with any
/// enforced gate failures), so unattributed advisory findings cannot override
/// a passing or warning audit verdict. For other commands, the rendered
/// verdict is the more severe of `gate` and [`github_check_conclusion`].
///
/// This body is the surface a rerun edits in place. A provider review body is
/// a point-in-time record that no later run can rewrite, which is why the run
/// verdict lives here and not there.
#[must_use]
#[expect(clippy::expect_used, reason = "formatting into String is infallible")]
pub fn render_pr_comment_with_verdict(
    input: &PrCommentRenderInput<'_>,
    gate: Option<ReviewCheckConclusion>,
) -> String {
    let marker = format!("<!-- fallow-id: {} -->", input.marker_id);
    let title = command_title(input.command);
    let (inherited, active): (Vec<&CiIssue>, Vec<&CiIssue>) = input
        .issues
        .iter()
        .partition(|issue| issue.is_ungated_inherited());
    let verdict = pr_comment_conclusion(input.command, input.issues, gate);

    let mut out = String::new();
    out.push_str(&marker);
    out.push('\n');
    // The verdict is the heading, so a reader scanning the timeline sees the
    // result first; the report title follows in the line under it.
    write!(&mut out, "### {}\n\n", pr_comment_verdict(verdict)).expect("write to string");
    render_pr_comment_headline(
        &mut out,
        title,
        input.provider,
        verdict,
        &active,
        inherited.len(),
    );
    if let Some(note) = input
        .status_note
        .map(str::trim)
        .filter(|note| !note.is_empty())
    {
        write!(&mut out, "> {note}\n\n").expect("write to string");
    }
    render_pr_comment_sections(&mut out, input, &active, inherited);
    let trailing = input
        .trailing_section
        .map(str::trim)
        .filter(|section| !section.is_empty());
    if let Some(section) = trailing.filter(|_| input.layout != crate::PrCommentLayout::GateOnly) {
        out.push_str(section);
        out.push_str("\n\n");
    }
    out.push_str("Generated by fallow.");
    out
}

/// Truncation metadata matching the rows rendered by [`render_pr_comment_with_verdict`].
#[must_use]
pub fn pr_comment_truncation(input: &PrCommentRenderInput<'_>) -> crate::PrCommentTruncation {
    let total_findings = input.issues.len();
    let shown_findings = match input.layout {
        crate::PrCommentLayout::GateOnly | crate::PrCommentLayout::Compact => 0,
        crate::PrCommentLayout::Default | crate::PrCommentLayout::Details => {
            let (inherited, active): (Vec<&CiIssue>, Vec<&CiIssue>) = input
                .issues
                .iter()
                .partition(|issue| issue.is_ungated_inherited());
            let active_shown: usize = group_by_category(&active, input.category_for_rule)
                .into_iter()
                .map(|(_, group_issues)| group_issues.len().min(input.max_comments))
                .sum();
            active_shown + inherited.len().min(input.max_comments)
        }
    };
    crate::PrCommentTruncation {
        truncated: shown_findings < total_findings,
        shown_findings,
        total_findings,
    }
}

fn pr_comment_conclusion(
    command: &str,
    issues: &[CiIssue],
    gate: Option<ReviewCheckConclusion>,
) -> ReviewCheckConclusion {
    if command == "audit" {
        gate.unwrap_or_else(|| github_check_conclusion(issues))
    } else {
        most_severe_conclusion(github_check_conclusion(issues), gate)
    }
}

#[expect(clippy::expect_used, reason = "formatting into String is infallible")]
fn render_pr_comment_headline(
    out: &mut String,
    title: &str,
    provider: CiProvider,
    verdict: ReviewCheckConclusion,
    active: &[&CiIssue],
    inherited_count: usize,
) {
    let inherited_suffix = if inherited_count == 0 {
        String::new()
    } else {
        format!(" ({inherited_count} inherited, not gated)")
    };
    if active.is_empty() && inherited_count == 0 {
        write!(
            out,
            "Fallow {title}, no findings for this {}.\n\n",
            change_noun(provider)
        )
        .expect("write to string");
    } else if active.is_empty() {
        let scope_phrase = if verdict == ReviewCheckConclusion::Failure {
            "no new findings shown for this"
        } else {
            "no new findings for this"
        };
        write!(
            out,
            "Fallow {title}, {scope_phrase} {}{inherited_suffix}.\n\n",
            change_noun(provider)
        )
        .expect("write to string");
    } else {
        write!(
            out,
            "Fallow {title}, {}{inherited_suffix}.\n\n",
            severity_count_line(active)
        )
        .expect("write to string");
    }
}

fn render_pr_comment_sections<'a>(
    out: &mut String,
    input: &PrCommentRenderInput<'a>,
    active: &[&'a CiIssue],
    mut inherited: Vec<&'a CiIssue>,
) {
    let groups = group_by_category(active, input.category_for_rule);
    match input.layout {
        crate::PrCommentLayout::GateOnly => {}
        crate::PrCommentLayout::Compact => render_category_table(out, &groups),
        crate::PrCommentLayout::Default | crate::PrCommentLayout::Details => {
            let table = FindingsTable {
                max: input.max_comments,
                open: input.layout == crate::PrCommentLayout::Details,
                docs_url_for_rule: input.docs_url_for_rule,
                use_gate_severity: true,
            };
            for (category, mut group_issues) in groups {
                group_issues.sort_by_key(|issue| sticky_severity_label(issue) != "error");
                let label = summary_label(category, group_issues.len(), input.max_comments);
                render_findings_table(out, &group_issues, &table, &label);
            }
            if !inherited.is_empty() {
                inherited
                    .sort_by_key(|issue| review_label_from_codeclimate(&issue.severity) != "error");
                let inherited_table = FindingsTable {
                    max: input.max_comments,
                    open: false,
                    docs_url_for_rule: input.docs_url_for_rule,
                    use_gate_severity: false,
                };
                let label = inherited_summary_label(inherited.len(), input.max_comments);
                render_findings_table(out, &inherited, &inherited_table, &label);
            }
        }
    }
}

/// Severity label for active findings on sticky PR comment surfaces. Non-gating
/// audit findings (worsened under `--worsened warn`/`off`, test-file exempt)
/// display as `warning` so counts, tables, and annotations agree with a
/// `Review needed` heading.
fn sticky_severity_label(issue: &CiIssue) -> &'static str {
    if matches!(
        issue.audit.and_then(|audit| audit.gate),
        Some(
            crate::AuditReviewGate::NotGatedWorsenedWarn
                | crate::AuditReviewGate::NotGatedWorsenedOff
                | crate::AuditReviewGate::NotGatedTestFile
        )
    ) {
        return "warning";
    }
    review_label_from_codeclimate(&issue.severity)
}

/// `19 findings: 4 errors, 15 warnings`. The words match the severity column
/// of the tables, so the line and the rows count the same thing.
fn severity_count_line(issues: &[&CiIssue]) -> String {
    format!(
        "{}: {}",
        count_noun(issues.len(), "finding", "findings"),
        severity_counts(issues)
    )
}

/// `4 errors, 15 warnings`, leaving out a severity with no finding.
fn severity_counts(issues: &[&CiIssue]) -> String {
    let errors = issues
        .iter()
        .filter(|issue| sticky_severity_label(issue) == "error")
        .count();
    let warnings = issues.len() - errors;
    match (errors, warnings) {
        (0, _) => count_noun(warnings, "warning", "warnings"),
        (_, 0) => count_noun(errors, "error", "errors"),
        _ => format!(
            "{}, {}",
            count_noun(errors, "error", "errors"),
            count_noun(warnings, "warning", "warnings")
        ),
    }
}

/// The verdict of the sticky comment as one line, for the check run title:
/// `Quality gate failed: 4 errors, 15 warnings`, or the verdict alone when
/// there is no finding. The words are the same as in the comment heading.
#[must_use]
pub fn pr_verdict_title(issues: &[CiIssue], gate: Option<ReviewCheckConclusion>) -> String {
    pr_verdict_title_for_command("", issues, gate)
}

/// [`pr_verdict_title`] with the command name, so `audit` follows its explicit
/// gate verdict directly just as [`render_pr_comment_with_verdict`] does.
#[must_use]
pub fn pr_verdict_title_for_command(
    command: &str,
    issues: &[CiIssue],
    gate: Option<ReviewCheckConclusion>,
) -> String {
    let active: Vec<&CiIssue> = issues
        .iter()
        .filter(|issue| !issue.is_ungated_inherited())
        .collect();
    let verdict = pr_comment_verdict(pr_comment_conclusion(command, issues, gate));
    if active.is_empty() {
        verdict.to_owned()
    } else {
        format!("{verdict}: {}", severity_counts(&active))
    }
}

fn count_noun(count: usize, singular: &str, plural: &str) -> String {
    format!("{count} {}", if count == 1 { singular } else { plural })
}

/// The compact layout: one row per section instead of one row per finding.
#[expect(clippy::expect_used, reason = "formatting into String is infallible")]
fn render_category_table(out: &mut String, groups: &[(&'static str, Vec<&CiIssue>)]) {
    if groups.is_empty() {
        return;
    }
    out.push_str("| Section | Errors | Warnings |\n| --- | --: | --: |\n");
    for (category, issues) in groups {
        let errors = issues
            .iter()
            .filter(|issue| sticky_severity_label(issue) == "error")
            .count();
        writeln!(out, "| {category} | {errors} | {} |", issues.len() - errors)
            .expect("write to string");
    }
    out.push('\n');
}

/// Verdict line rendered under the sticky comment heading.
const fn pr_comment_verdict(conclusion: ReviewCheckConclusion) -> &'static str {
    match conclusion {
        ReviewCheckConclusion::Failure => "Quality gate failed",
        ReviewCheckConclusion::Neutral => "Review needed",
        ReviewCheckConclusion::Success => "Quality gate passed",
    }
}

const fn conclusion_rank(conclusion: ReviewCheckConclusion) -> u8 {
    match conclusion {
        ReviewCheckConclusion::Success => 0,
        ReviewCheckConclusion::Neutral => 1,
        ReviewCheckConclusion::Failure => 2,
    }
}

const fn most_severe_conclusion(
    derived: ReviewCheckConclusion,
    gate: Option<ReviewCheckConclusion>,
) -> ReviewCheckConclusion {
    match gate {
        Some(gate) if conclusion_rank(gate) > conclusion_rank(derived) => gate,
        _ => derived,
    }
}

/// Rule ids whose findings describe project-wide config state rather than a
/// change touching a specific source line.
pub const PROJECT_LEVEL_RULE_IDS: &[&str] = &[
    "fallow/unused-catalog-entry",
    "fallow/empty-catalog-group",
    "fallow/unresolved-catalog-reference",
    "fallow/unused-dependency-override",
    "fallow/misconfigured-dependency-override",
    "fallow/unused-dependency",
    "fallow/unused-dev-dependency",
    "fallow/unused-optional-dependency",
    "fallow/type-only-dependency",
    "fallow/test-only-dependency",
    "fallow/dev-dependency-in-production",
];

/// Whether findings for `rule_id` describe the whole project (e.g. dependency
/// rules) rather than a specific file location.
#[must_use]
pub fn is_project_level_rule(rule_id: &str) -> bool {
    PROJECT_LEVEL_RULE_IDS.contains(&rule_id)
}

/// Rules whose findings a diff-scoped analysis keeps when the diff touches
/// any file of the finding, not only its anchored line: an unused file and
/// the member files of a cycle (`fallow_engine::diff_scope`). The location
/// and the `other_locations` of such a finding name those files.
pub const FILE_SCOPED_RULE_IDS: &[&str] = &[
    "fallow/unused-file",
    "fallow/circular-dependency",
    "fallow/re-export-cycle",
    "fallow/package-cycle",
];

/// Whether a diff-scoped analysis keeps findings for `rule_id` at file scope.
#[must_use]
pub fn is_file_scoped_rule(rule_id: &str) -> bool {
    FILE_SCOPED_RULE_IDS.contains(&rule_id)
}

/// Section order for the sticky comment. Every category the rule registry
/// carries is listed, so a new bucket does not sort alphabetically into the
/// middle of the report. "Other" collects rules a downstream consumer added
/// without registering, and sorts last by construction.
const CATEGORY_ORDER: [&str; 11] = [
    "Dead code",
    "Dependencies",
    "Duplication",
    "Health",
    "Architecture",
    "Policy",
    "Security",
    "Flags",
    "Suppressions",
    "Tests",
    "Other",
];

fn group_by_category<'a>(
    issues: &[&'a CiIssue],
    category_for_rule: &dyn Fn(&str) -> &'static str,
) -> Vec<(&'static str, Vec<&'a CiIssue>)> {
    let mut buckets: std::collections::BTreeMap<&'static str, Vec<&CiIssue>> =
        std::collections::BTreeMap::new();
    for &issue in issues {
        let category = category_for_rule(&issue.rule_id);
        buckets.entry(category).or_default().push(issue);
    }
    let mut ordered: Vec<(&'static str, Vec<&CiIssue>)> = Vec::with_capacity(buckets.len());
    for category in CATEGORY_ORDER {
        if let Some(items) = buckets.remove(category) {
            ordered.push((category, items));
        }
    }
    for (category, items) in buckets {
        ordered.push((category, items));
    }
    ordered
}

/// Collapsible-section label for a findings category: appends "showing N"
/// when the table is capped below the category's total.
#[must_use]
pub fn summary_label(category: &str, total: usize, max: usize) -> String {
    if total > max {
        format!("{category} ({total}, showing {max})")
    } else {
        format!("{category} ({total})")
    }
}

fn inherited_summary_label(total: usize, max: usize) -> String {
    if total > max {
        format!("Inherited ({total}, showing {max}, not gated)")
    } else {
        format!("Inherited ({total}, not gated)")
    }
}

struct FindingsTable<'a> {
    max: usize,
    open: bool,
    docs_url_for_rule: &'a dyn Fn(&str) -> Option<String>,
    use_gate_severity: bool,
}

#[expect(clippy::expect_used, reason = "formatting into String is infallible")]
fn render_findings_table(
    out: &mut String,
    issues: &[&CiIssue],
    table: &FindingsTable<'_>,
    summary: &str,
) {
    let open = if table.open { " open" } else { "" };
    writeln!(out, "<details{open}>\n<summary>{summary}</summary>\n").expect("write to string");
    out.push_str("| Severity | Rule | Location | Description |\n");
    out.push_str("| --- | --- | --- | --- |\n");
    for issue in issues.iter().take(table.max) {
        let severity = if table.use_gate_severity {
            sticky_severity_label(issue)
        } else {
            review_label_from_codeclimate(&issue.severity)
        };
        writeln!(
            out,
            "| {} | {} | {} | {} |",
            severity,
            rule_link(&issue.rule_id, table.docs_url_for_rule),
            markdown_table_code_span(&format!("{}:{}", issue.path, issue.line)),
            markdown_table_prose(&issue.description),
        )
        .expect("write to string");
    }
    if issues.len() > table.max {
        writeln!(
            out,
            "\nThe table shows {} of {} findings. Run fallow locally to see each finding.",
            table.max,
            issues.len(),
        )
        .expect("write to string");
    }
    out.push_str("\n</details>\n\n");
}

/// The rule id as a code span, linked to its docs page when the rule has one.
fn rule_link(rule_id: &str, docs_url_for_rule: &dyn Fn(&str) -> Option<String>) -> String {
    let span = markdown_table_code_span(rule_id);
    match docs_url_for_rule(rule_id) {
        Some(url) => format!("[{span}]({url})"),
        None => span,
    }
}

/// Human-readable report title for a fallow command name, e.g. `dupes` maps
/// to "duplication report".
#[must_use]
pub fn command_title(command: &str) -> &'static str {
    match command {
        "dead-code" | "check" => "codebase report",
        "architecture" => "architecture report",
        "dupes" => "duplication report",
        "health" => "health report",
        "audit" => "audit report",
        "security" => "security report",
        "fix" => "fix report",
        "" | "combined" => "combined report",
        _ => "report",
    }
}

/// How the provider names a change proposal ("pull request" / "merge request").
const fn change_noun(provider: CiProvider) -> &'static str {
    match provider {
        CiProvider::Github => "pull request",
        CiProvider::Gitlab => "merge request",
    }
}

/// The provider's diff tab, where inline review comments are read.
const fn changes_tab(provider: CiProvider) -> &'static str {
    match provider {
        CiProvider::Github => "Files changed",
        CiProvider::Gitlab => "Changes",
    }
}

/// Render a provider-specific review envelope from typed CI issues.
#[must_use]
pub fn render_review_envelope(
    input: &ReviewEnvelopeRenderInput<'_>,
    status_message: Option<&str>,
) -> ReviewEnvelopeRenderResult {
    render_review_envelope_with_id(input, None, None, status_message)
}

/// Render a review envelope with an explicit gate conclusion and status.
#[must_use]
pub fn render_review_envelope_with_conclusion(
    input: &ReviewEnvelopeRenderInput<'_>,
    conclusion: ReviewCheckConclusion,
    status_message: Option<&str>,
) -> ReviewEnvelopeRenderResult {
    render_review_envelope_with_id(input, None, Some(conclusion), status_message)
}

/// Render a review envelope whose bodies carry the supplied review scope.
#[must_use]
pub fn render_scoped_review_envelope(
    input: &ReviewEnvelopeRenderInput<'_>,
    review_id: &ReviewId,
    status_message: Option<&str>,
) -> ReviewEnvelopeRenderResult {
    render_review_envelope_with_id(input, Some(review_id), None, status_message)
}

/// Render a scoped review envelope with an explicit gate conclusion and status.
#[must_use]
pub fn render_scoped_review_envelope_with_conclusion(
    input: &ReviewEnvelopeRenderInput<'_>,
    review_id: &ReviewId,
    conclusion: ReviewCheckConclusion,
    status_message: Option<&str>,
) -> ReviewEnvelopeRenderResult {
    render_review_envelope_with_id(input, Some(review_id), Some(conclusion), status_message)
}

fn render_review_envelope_with_id(
    input: &ReviewEnvelopeRenderInput<'_>,
    review_id: Option<&ReviewId>,
    conclusion: Option<ReviewCheckConclusion>,
    status_message: Option<&str>,
) -> ReviewEnvelopeRenderResult {
    let grouped = group_review_issues_by_path_line(input.issues, input.max_comments);

    let comments: Vec<ReviewComment> = grouped
        .groups
        .iter()
        .map(|group| {
            render_review_comment_for_group_with_id(
                &ReviewCommentRenderInput {
                    provider: input.provider,
                    group,
                    gitlab_diff_refs: input.gitlab_diff_refs,
                    diff_index: input.diff_index,
                    path_prefix: input.path_prefix,
                    include_guidance: input.include_guidance,
                    suggestion_block: input.suggestion_block,
                    guidance_block: input.guidance_block,
                    docs_url_for_rule: input.docs_url_for_rule,
                },
                review_id,
            )
        })
        .collect();

    let conclusion = conclusion.unwrap_or_else(|| github_check_conclusion(input.issues));
    let summary_text = review_summary_text(
        input.command,
        input.provider,
        comments.len(),
        status_message,
        input.trailing_section,
    );
    let summary_fp = summary_fingerprint(&summary_text);
    let summary_marker = review_markers(&summary_fp, review_id);
    let body = format!("{summary_text}{summary_marker}");
    let summary = ReviewEnvelopeSummary {
        body: body.clone(),
        fingerprint: summary_fp,
    };

    let truncation = ReviewEnvelopeTruncation {
        body: comments.iter().any(review_comment_truncated),
        comment_limit: grouped.truncated,
    };

    ReviewEnvelopeRenderResult {
        envelope: build_review_envelope_output(input.provider, body, summary, comments, conclusion),
        truncation,
    }
}

/// Review body: what this review carries and where to read it.
///
/// No run verdict. A provider review is a point-in-time record that a later
/// run cannot rewrite, so a verdict rendered here keeps asserting a state the
/// editable sticky comment has already moved on from. The machine-readable
/// gate result still travels on `meta.check_conclusion`.
fn review_summary_text(
    command: &str,
    provider: CiProvider,
    comment_count: usize,
    status_message: Option<&str>,
    trailing_section: Option<&str>,
) -> String {
    let status = status_message.map_or_else(String::new, |message| format!("\n\n> {message}"));
    let section = trailing_section
        .map(str::trim)
        .filter(|section| !section.is_empty())
        .map_or_else(String::new, |section| format!("\n\n{section}"));
    format!(
        "### Fallow {}{}\n\n{}{}\n\n<!-- fallow-review -->",
        command_title(command),
        status,
        inline_comment_line(provider, comment_count),
        section,
    )
}

fn inline_comment_line(provider: CiProvider, count: usize) -> String {
    if count == 0 {
        return format!(
            "No findings anchored to the changed lines in this {}.",
            change_noun(provider)
        );
    }
    format!(
        "{count} inline comment{} on the changed lines. Open the {} tab to review.",
        if count == 1 { "" } else { "s" },
        changes_tab(provider),
    )
}

/// Review issues grouped per `(path, line)` for one-comment-per-location
/// rendering.
#[derive(Debug, PartialEq, Eq)]
pub struct GroupedReviewIssues<'a> {
    /// One group per distinct location, in input order.
    pub groups: Vec<Vec<&'a CiIssue>>,
    /// True when the group cap cut off remaining issues.
    pub truncated: bool,
}

/// Group consecutive same-(path, line) issues. Input is already sorted by
/// `(path, line, fingerprint)` so a single linear pass collects runs.
#[must_use]
pub fn group_review_issues_by_path_line(
    issues: &[CiIssue],
    max_groups: usize,
) -> GroupedReviewIssues<'_> {
    if max_groups == 0 {
        return GroupedReviewIssues {
            groups: Vec::new(),
            truncated: !issues.is_empty(),
        };
    }
    let mut groups: Vec<Vec<&CiIssue>> = Vec::with_capacity(max_groups.min(issues.len()));
    let mut current: Vec<&CiIssue> = Vec::new();
    let mut current_key: Option<(&str, u64)> = None;
    for issue in issues {
        let key = (issue.path.as_str(), issue.line);
        if Some(key) != current_key {
            if !current.is_empty() {
                groups.push(std::mem::take(&mut current));
                if groups.len() == max_groups {
                    return GroupedReviewIssues {
                        groups,
                        truncated: true,
                    };
                }
            }
            current_key = Some(key);
        }
        current.push(issue);
    }
    if !current.is_empty() && groups.len() < max_groups {
        groups.push(current);
    }
    GroupedReviewIssues {
        groups,
        truncated: false,
    }
}

fn review_comment_truncated(comment: &ReviewComment) -> bool {
    match comment {
        ReviewComment::GitHub(comment) => comment.truncated,
        ReviewComment::GitLab(comment) => comment.truncated,
    }
}

/// Inputs for rendering one inline review comment from a location group.
pub struct ReviewCommentRenderInput<'a, 'group> {
    /// CI provider whose comment shape to produce.
    pub provider: CiProvider,
    /// Issues sharing the same `(path, line)`; the first is the representative.
    pub group: &'a [&'group CiIssue],
    /// Required for GitLab positioned discussions; ignored for GitHub.
    pub gitlab_diff_refs: Option<&'a ReviewGitlabDiffRefs>,
    /// Diff index used to resolve renamed paths for GitLab positions.
    pub diff_index: Option<&'a DiffIndex>,
    /// Prepended to every emitted path after diff lookups have run.
    pub path_prefix: &'a str,
    /// Whether to append per-finding guidance blocks to the body.
    pub include_guidance: bool,
    /// Produces a provider-specific suggestion block for a finding, when one
    /// applies.
    pub suggestion_block: &'a dyn Fn(CiProvider, &CiIssue) -> Option<String>,
    /// Produces a guidance block for a finding, when one applies.
    pub guidance_block: &'a dyn Fn(&CiIssue) -> Option<String>,
    /// Maps a rule id to the URL of its docs page, when the rule has one.
    pub docs_url_for_rule: &'a dyn Fn(&str) -> Option<String>,
}

/// Render one comment from a group of issues sharing the same `(path, line)`.
#[must_use]
pub fn render_review_comment_for_group(input: &ReviewCommentRenderInput<'_, '_>) -> ReviewComment {
    render_review_comment_for_group_with_id(input, None)
}

fn render_review_comment_for_group_with_id(
    input: &ReviewCommentRenderInput<'_, '_>,
    review_id: Option<&ReviewId>,
) -> ReviewComment {
    assert!(
        !input.group.is_empty(),
        "group_review_issues_by_path_line never yields empty"
    );
    let representative = input.group[0];
    let fingerprint = if input.group.len() == 1 {
        representative.fingerprint.clone()
    } else {
        let constituents: Vec<&str> = input.group.iter().map(|i| i.fingerprint.as_str()).collect();
        composite_fingerprint(&constituents)
    };
    let legacy_fingerprint = group_legacy_fingerprint(input.group);

    let content = build_merged_comment_content(input);
    let marker_line = review_markers(&fingerprint, review_id);
    let (body, truncated) = cap_body_with_marker(&content, &marker_line);

    build_review_comment(ReviewCommentInput {
        provider: input.provider,
        representative,
        gitlab_diff_refs: input.gitlab_diff_refs,
        diff_index: input.diff_index,
        path_prefix: input.path_prefix,
        body,
        fingerprint,
        legacy_fingerprint,
        truncated,
    })
}

/// The fingerprint an older Fallow release gave a comment for `group`, or
/// `None` when no issue in the group has a legacy fingerprint.
///
/// A merged comment hashes the legacy fingerprint of each constituent, or its
/// fingerprint when the constituent has no legacy value. This is the value
/// that the older release wrote into the merged marker.
fn group_legacy_fingerprint(group: &[&CiIssue]) -> Option<String> {
    if group.iter().all(|issue| issue.legacy_fingerprint.is_none()) {
        return None;
    }
    if let [issue] = group {
        return issue.legacy_fingerprint.clone();
    }
    let constituents: Vec<&str> = group
        .iter()
        .map(|issue| {
            issue
                .legacy_fingerprint
                .as_deref()
                .unwrap_or(issue.fingerprint.as_str())
        })
        .collect();
    Some(composite_fingerprint(&constituents))
}

#[expect(clippy::expect_used, reason = "formatting into String is infallible")]
fn build_merged_comment_content(input: &ReviewCommentRenderInput<'_, '_>) -> String {
    let mut content = String::new();
    for (index, issue) in input.group.iter().enumerate() {
        let label = review_label_from_codeclimate(&issue.severity);
        if index > 0 {
            content.push_str("\n\n");
        }
        let audit_label = issue
            .audit
            .map(|audit| format!(" ({})", audit.label()))
            .unwrap_or_default();
        write!(
            content,
            "**{}**{} {}: {}",
            label,
            audit_label,
            rule_link(&issue.rule_id, input.docs_url_for_rule),
            markdown_table_prose(&issue.description)
        )
        .expect("write to String is infallible");
        if !issue.other_locations.is_empty() {
            content.push_str("\n\nAlso in: ");
            let locations = issue
                .other_locations
                .iter()
                .map(|location| {
                    let path = apply_path_prefix(input.path_prefix, &location.path);
                    markdown_code_span(&line_range(&path, location.line, location.end_line))
                })
                .collect::<Vec<_>>()
                .join(", ");
            content.push_str(&locations);
        }
        if let Some(suggestion) = (input.suggestion_block)(input.provider, issue) {
            content.push_str(&suggestion);
        }
        if input.include_guidance
            && let Some(guidance) = (input.guidance_block)(issue)
        {
            content.push_str(&guidance);
        }
    }
    content
}

struct ReviewCommentInput<'a> {
    provider: CiProvider,
    representative: &'a CiIssue,
    gitlab_diff_refs: Option<&'a ReviewGitlabDiffRefs>,
    diff_index: Option<&'a DiffIndex>,
    path_prefix: &'a str,
    body: String,
    fingerprint: String,
    legacy_fingerprint: Option<String>,
    truncated: bool,
}

fn build_review_comment(input: ReviewCommentInput<'_>) -> ReviewComment {
    let ReviewCommentInput {
        provider,
        representative,
        gitlab_diff_refs,
        diff_index,
        path_prefix,
        body,
        fingerprint,
        legacy_fingerprint,
        truncated,
    } = input;
    match provider {
        CiProvider::Github => ReviewComment::GitHub(GitHubReviewComment {
            path: apply_path_prefix(path_prefix, &representative.path),
            line: u32::try_from(representative.line).unwrap_or(u32::MAX),
            side: GitHubReviewSide::Right,
            body,
            fingerprint,
            legacy_fingerprint,
            truncated,
        }),
        CiProvider::Gitlab => {
            // Renames resolve on the analysis-root-relative path, before the
            // presentation prefix goes on: the diff's keys never carry it.
            let old_rel = diff_index
                .and_then(|di| di.old_path_for_root_relative(&representative.path))
                .map_or_else(|| representative.path.clone(), Cow::into_owned);
            let new_path = apply_path_prefix(path_prefix, &representative.path);
            let old_path = apply_path_prefix(path_prefix, &old_rel);
            let position = GitLabReviewPosition {
                base_sha: gitlab_diff_refs.map(|r| r.base_sha.clone()),
                start_sha: gitlab_diff_refs.map(|r| r.start_sha.clone()),
                head_sha: gitlab_diff_refs.map(|r| r.head_sha.clone()),
                position_type: GitLabReviewPositionType::Text,
                old_path,
                new_path,
                new_line: u32::try_from(representative.line).unwrap_or(u32::MAX),
            };
            ReviewComment::GitLab(GitLabReviewComment {
                body,
                position,
                fingerprint,
                legacy_fingerprint,
                truncated,
            })
        }
    }
}

/// Append `marker_line` to `content`, truncating `content` on a char boundary
/// so the whole body stays within [`MAX_COMMENT_BODY_BYTES`]. The marker is
/// never sacrificed. Returns the body and whether truncation happened.
#[must_use]
pub fn cap_body_with_marker(content: &str, marker_line: &str) -> (String, bool) {
    let intact_len = content.len() + marker_line.len();
    if intact_len <= MAX_COMMENT_BODY_BYTES {
        let mut out = String::with_capacity(intact_len);
        out.push_str(content);
        out.push_str(marker_line);
        return (out, false);
    }
    let reserved = marker_line.len() + TRUNCATION_SUFFIX.len();
    let budget = MAX_COMMENT_BODY_BYTES.saturating_sub(reserved);
    let mut cut = budget.min(content.len());
    while cut > 0 && !content.is_char_boundary(cut) {
        cut -= 1;
    }
    let mut out = String::with_capacity(MAX_COMMENT_BODY_BYTES);
    out.push_str(&content[..cut]);
    out.push_str(TRUNCATION_SUFFIX);
    out.push_str(marker_line);
    (out, true)
}

/// `path:3` for a one-line range, `path:3-9` otherwise.
fn line_range(path: &str, line: u64, end_line: u64) -> String {
    if end_line > line {
        format!("{path}:{line}-{end_line}")
    } else {
        format!("{path}:{line}")
    }
}

/// Map a CodeClimate severity name to the severity word of the PR surfaces:
/// `error` for major and above, `warning` otherwise. GitHub annotations use
/// the same two words.
#[must_use]
pub const fn review_label_from_codeclimate(severity_name: &str) -> &'static str {
    match severity_name.as_bytes() {
        b"major" | b"critical" | b"blocker" => "error",
        _ => "warning",
    }
}

fn issue_conclusion(issue: &CiIssue) -> Option<ReviewCheckConclusion> {
    if issue.is_ungated_inherited() {
        return None;
    }
    match issue.audit.and_then(|audit| audit.gate) {
        Some(
            crate::AuditReviewGate::NotGatedWorsenedWarn
            | crate::AuditReviewGate::NotGatedWorsenedOff
            | crate::AuditReviewGate::NotGatedTestFile,
        ) => Some(ReviewCheckConclusion::Neutral),
        Some(crate::AuditReviewGate::NotGatedNewOnly) => None,
        None | Some(crate::AuditReviewGate::Gated) => Some(
            if matches!(issue.severity.as_str(), "major" | "critical" | "blocker") {
                ReviewCheckConclusion::Failure
            } else {
                ReviewCheckConclusion::Neutral
            },
        ),
    }
}

/// GitHub check conclusion for a set of findings: `Failure` when any gating
/// finding is major or above, `Success` when none affect the gate, `Neutral`
/// otherwise.
#[must_use]
pub fn github_check_conclusion(issues: &[CiIssue]) -> ReviewCheckConclusion {
    let mut conclusion = ReviewCheckConclusion::Success;
    for issue in issues {
        if let Some(next) = issue_conclusion(issue) {
            conclusion = most_severe_conclusion(conclusion, Some(next));
        }
    }
    conclusion
}

fn build_review_envelope_output(
    provider: CiProvider,
    body: String,
    summary: ReviewEnvelopeSummary,
    comments: Vec<ReviewComment>,
    conclusion: ReviewCheckConclusion,
) -> ReviewEnvelopeOutput {
    match provider {
        CiProvider::Github => ReviewEnvelopeOutput {
            event: Some(ReviewEnvelopeEvent::Comment),
            body,
            summary,
            comments,
            marker_regex: default_marker_regex(),
            marker_regex_flags: default_marker_regex_flags(),
            meta: ReviewEnvelopeMeta {
                schema: ReviewEnvelopeSchema::V3,
                provider: ReviewProvider::Github,
                check_conclusion: Some(conclusion),
            },
        },
        CiProvider::Gitlab => ReviewEnvelopeOutput {
            event: None,
            body,
            summary,
            comments,
            marker_regex: default_marker_regex(),
            marker_regex_flags: default_marker_regex_flags(),
            meta: ReviewEnvelopeMeta {
                schema: ReviewEnvelopeSchema::V3,
                provider: ReviewProvider::Gitlab,
                check_conclusion: None,
            },
        },
    }
}

fn review_markers(fingerprint: &str, review_id: Option<&ReviewId>) -> String {
    let fingerprint = format!("\n\n{MARKER_PREFIX_V3}{fingerprint}{MARKER_SUFFIX_V3}");
    match review_id {
        Some(review_id) => format!("{fingerprint}\n{}", review_id_marker(review_id)),
        None => fingerprint,
    }
}

/// Stable fingerprint for a summary comment body.
#[must_use]
pub fn summary_fingerprint(body: &str) -> String {
    fingerprint_hash(&[body])
}

/// Order-independent fingerprint for a comment merged from several findings:
/// constituents are sorted before hashing and the result carries a `merged:`
/// prefix.
#[must_use]
pub fn composite_fingerprint(constituents: &[&str]) -> String {
    let mut sorted: Vec<&str> = constituents.to_vec();
    sorted.sort_unstable();
    let joined = sorted.join(":");
    format!("merged:{}", fingerprint_hash(&[joined.as_str()]))
}

#[cfg(test)]
#[path = "ci_output_audit_tests.rs"]
mod audit_tests;

#[cfg(test)]
#[path = "ci_output_tests.rs"]
mod tests;
