use super::*;
use crate::{AuditFindingAttribution, AuditGateExemption, AuditReviewContext, AuditReviewGate};

fn category_for_rule(rule_id: &str) -> &'static str {
    match rule_id {
        "fallow/high-complexity" => "Health",
        "fallow/circular-dependency" => "Architecture",
        _ => "Dead code",
    }
}

fn audit_issue(
    rule_id: &str,
    severity: &str,
    path: &str,
    attribution: AuditFindingAttribution,
    gate_exemption: Option<AuditGateExemption>,
    gate: Option<AuditReviewGate>,
) -> CiIssue {
    CiIssue {
        rule_id: rule_id.to_owned(),
        description: format!("Finding in {path}"),
        severity: severity.to_owned(),
        path: path.to_owned(),
        line: 1,
        end_line: None,
        other_locations: Vec::new(),
        fingerprint: format!("{rule_id}:{path}"),
        legacy_fingerprint: None,
        audit: Some(AuditReviewContext {
            attribution,
            gate_exemption,
            gate,
        }),
    }
}

fn render_audit(
    issues: &[CiIssue],
    gate: Option<ReviewCheckConclusion>,
    layout: crate::PrCommentLayout,
    max_comments: usize,
) -> String {
    render_pr_comment_with_verdict(
        &PrCommentRenderInput {
            command: "audit",
            provider: CiProvider::Github,
            issues,
            marker_id: "fallow-results".to_owned(),
            max_comments,
            category_for_rule: &category_for_rule,
            docs_url_for_rule: &|_| None,
            trailing_section: None,
            status_note: None,
            layout,
        },
        gate,
    )
}

#[test]
fn check_conclusion_ignores_ungated_inherited_and_caps_non_gating_findings() {
    let inherited = audit_issue(
        "fallow/circular-dependency",
        "major",
        "src/a.ts",
        AuditFindingAttribution::Inherited,
        None,
        Some(AuditReviewGate::NotGatedNewOnly),
    );
    let inherited_test = audit_issue(
        "fallow/high-complexity",
        "major",
        "src/a.test.ts",
        AuditFindingAttribution::Inherited,
        Some(AuditGateExemption::TestFile),
        Some(AuditReviewGate::NotGatedTestFile),
    );
    assert_eq!(
        github_check_conclusion(&[inherited.clone(), inherited_test]),
        ReviewCheckConclusion::Success
    );

    let worsened_warn = audit_issue(
        "fallow/high-complexity",
        "major",
        "src/b.ts",
        AuditFindingAttribution::Worsened,
        None,
        Some(AuditReviewGate::NotGatedWorsenedWarn),
    );
    assert_eq!(
        github_check_conclusion(&[inherited.clone(), worsened_warn]),
        ReviewCheckConclusion::Neutral
    );

    let introduced_test = audit_issue(
        "fallow/high-complexity",
        "major",
        "src/c.test.ts",
        AuditFindingAttribution::Introduced,
        Some(AuditGateExemption::TestFile),
        Some(AuditReviewGate::NotGatedTestFile),
    );
    assert_eq!(
        github_check_conclusion(&[introduced_test]),
        ReviewCheckConclusion::Neutral
    );

    let introduced = audit_issue(
        "fallow/unused-export",
        "major",
        "src/d.ts",
        AuditFindingAttribution::Introduced,
        None,
        Some(AuditReviewGate::Gated),
    );
    assert_eq!(
        github_check_conclusion(&[inherited, introduced]),
        ReviewCheckConclusion::Failure
    );
}

#[test]
fn layouts_keep_inherited_findings_out_of_blocking_sections() {
    let inherited = audit_issue(
        "fallow/circular-dependency",
        "major",
        "src/a.ts",
        AuditFindingAttribution::Inherited,
        None,
        Some(AuditReviewGate::NotGatedNewOnly),
    );
    let introduced = audit_issue(
        "fallow/unused-export",
        "minor",
        "src/b.ts",
        AuditFindingAttribution::Introduced,
        None,
        Some(AuditReviewGate::Gated),
    );

    let details = render_audit(
        &[inherited.clone(), introduced.clone()],
        Some(ReviewCheckConclusion::Neutral),
        crate::PrCommentLayout::Details,
        50,
    );
    assert!(details.contains("### Review needed\n"), "{details}");
    assert!(
        details.contains("Fallow audit report, 1 finding: 1 warning (1 inherited, not gated)."),
        "{details}"
    );
    assert!(
        details.contains("<details open>\n<summary>Dead code (1)</summary>"),
        "active findings open in Details layout:\n{details}"
    );
    assert!(
        details.contains("<details>\n<summary>Inherited (1, not gated)</summary>"),
        "inherited findings stay collapsed in Details layout:\n{details}"
    );

    let compact = render_audit(
        &[inherited.clone(), introduced],
        Some(ReviewCheckConclusion::Neutral),
        crate::PrCommentLayout::Compact,
        50,
    );
    assert!(compact.contains("| Dead code | 0 | 1 |"), "{compact}");
    assert!(!compact.contains("Architecture"), "{compact}");
    assert!(!compact.contains("<details"), "{compact}");

    let gate_only = render_audit(
        std::slice::from_ref(&inherited),
        Some(ReviewCheckConclusion::Success),
        crate::PrCommentLayout::GateOnly,
        50,
    );
    assert!(
        gate_only.contains("### Quality gate passed\n"),
        "{gate_only}"
    );
    assert!(
        gate_only.contains("no new findings for this pull request (1 inherited, not gated)."),
        "{gate_only}"
    );
    assert!(!gate_only.contains("<details"), "{gate_only}");

    let capped = render_audit(
        &[
            inherited.clone(),
            audit_issue(
                "fallow/unused-export",
                "minor",
                "src/c.ts",
                AuditFindingAttribution::Inherited,
                None,
                Some(AuditReviewGate::NotGatedNewOnly),
            ),
            audit_issue(
                "fallow/unused-export",
                "major",
                "src/d.ts",
                AuditFindingAttribution::Inherited,
                None,
                Some(AuditReviewGate::NotGatedNewOnly),
            ),
        ],
        Some(ReviewCheckConclusion::Success),
        crate::PrCommentLayout::Default,
        2,
    );
    assert!(
        capped.contains("<summary>Inherited (3, showing 2, not gated)</summary>"),
        "{capped}"
    );
    assert_eq!(
        pr_verdict_title(&[inherited], Some(ReviewCheckConclusion::Success)),
        "Quality gate passed"
    );
}

#[test]
fn audit_explicit_verdict_is_not_overridden_by_unattributed_advisory_errors() {
    let stale_dupe_marker = CiIssue {
        rule_id: "fallow/stale-suppression".to_owned(),
        description: "Stale code-duplication suppression".to_owned(),
        severity: "major".to_owned(),
        path: "src/a.ts".to_owned(),
        line: 3,
        end_line: None,
        other_locations: Vec::new(),
        fingerprint: "stale:src/a.ts:3".to_owned(),
        legacy_fingerprint: None,
        audit: None,
    };
    let body = render_audit(
        std::slice::from_ref(&stale_dupe_marker),
        Some(ReviewCheckConclusion::Success),
        crate::PrCommentLayout::Default,
        50,
    );
    assert!(body.contains("### Quality gate passed\n"), "{body}");
    assert_eq!(
        pr_verdict_title_for_command(
            "audit",
            &[stale_dupe_marker],
            Some(ReviewCheckConclusion::Success),
        ),
        "Quality gate passed: 1 error"
    );
}

#[test]
fn failed_audit_with_only_inherited_diff_findings_qualifies_empty_headline() {
    let inherited = audit_issue(
        "fallow/circular-dependency",
        "major",
        "src/a.ts",
        AuditFindingAttribution::Inherited,
        None,
        Some(AuditReviewGate::NotGatedNewOnly),
    );
    let body = render_audit(
        &[inherited],
        Some(ReviewCheckConclusion::Failure),
        crate::PrCommentLayout::Default,
        50,
    );
    assert!(body.contains("### Quality gate failed\n"), "{body}");
    assert!(
        body.contains(
            "Fallow audit report, no new findings shown for this pull request (1 inherited, not gated)."
        ),
        "{body}"
    );
}

#[test]
fn worsened_warn_finding_renders_as_warning_across_sticky_surfaces() {
    let worsened = audit_issue(
        "fallow/high-complexity",
        "major",
        "src/a.ts",
        AuditFindingAttribution::Worsened,
        None,
        Some(AuditReviewGate::NotGatedWorsenedWarn),
    );
    let default_body = render_audit(
        std::slice::from_ref(&worsened),
        Some(ReviewCheckConclusion::Neutral),
        crate::PrCommentLayout::Default,
        50,
    );
    assert!(
        default_body.contains("### Review needed\n"),
        "{default_body}"
    );
    assert!(
        default_body.contains("Fallow audit report, 1 finding: 1 warning."),
        "{default_body}"
    );
    assert!(
        default_body.contains("| warning | `fallow/high-complexity` |"),
        "{default_body}"
    );

    let compact_body = render_audit(
        std::slice::from_ref(&worsened),
        Some(ReviewCheckConclusion::Neutral),
        crate::PrCommentLayout::Compact,
        50,
    );
    assert!(
        compact_body.contains("| Health | 0 | 1 |"),
        "{compact_body}"
    );
    assert_eq!(
        pr_verdict_title_for_command("audit", &[worsened], Some(ReviewCheckConclusion::Neutral),),
        "Review needed: 1 warning"
    );
}

#[test]
fn truncation_matches_layout_and_per_category_caps() {
    let health = audit_issue(
        "fallow/high-complexity",
        "major",
        "src/a.ts",
        AuditFindingAttribution::Introduced,
        None,
        Some(AuditReviewGate::Gated),
    );
    let dead_a = audit_issue(
        "fallow/unused-export",
        "major",
        "src/b.ts",
        AuditFindingAttribution::Introduced,
        None,
        Some(AuditReviewGate::Gated),
    );
    let dead_b = audit_issue(
        "fallow/unused-export",
        "minor",
        "src/c.ts",
        AuditFindingAttribution::Introduced,
        None,
        Some(AuditReviewGate::Gated),
    );
    let inherited = audit_issue(
        "fallow/circular-dependency",
        "major",
        "src/d.ts",
        AuditFindingAttribution::Inherited,
        None,
        Some(AuditReviewGate::NotGatedNewOnly),
    );

    let check = |issues: &[CiIssue], layout, max_comments| {
        pr_comment_truncation(&PrCommentRenderInput {
            command: "audit",
            provider: CiProvider::Github,
            issues,
            marker_id: "fallow-results".to_owned(),
            max_comments,
            category_for_rule: &category_for_rule,
            docs_url_for_rule: &|_| None,
            trailing_section: None,
            status_note: None,
            layout,
        })
    };

    let three_buckets = [health, dead_a.clone(), inherited.clone()];
    assert_eq!(
        check(&three_buckets, crate::PrCommentLayout::Default, 1),
        crate::PrCommentTruncation {
            truncated: false,
            shown_findings: 3,
            total_findings: 3,
        }
    );
    assert_eq!(
        check(&three_buckets, crate::PrCommentLayout::Compact, 1),
        crate::PrCommentTruncation {
            truncated: true,
            shown_findings: 0,
            total_findings: 3,
        }
    );
    assert_eq!(
        check(&three_buckets, crate::PrCommentLayout::GateOnly, 1),
        crate::PrCommentTruncation {
            truncated: true,
            shown_findings: 0,
            total_findings: 3,
        }
    );

    let capped_bucket = [dead_a, dead_b, inherited];
    assert_eq!(
        check(&capped_bucket, crate::PrCommentLayout::Default, 1),
        crate::PrCommentTruncation {
            truncated: true,
            shown_findings: 2,
            total_findings: 3,
        }
    );
}
