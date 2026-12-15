use super::*;

#[test]
fn a_parent_path_resolves_against_the_prefix() {
    assert_eq!(
        apply_path_prefix("packages/app", "src/a.ts"),
        "packages/app/src/a.ts"
    );
    assert_eq!(
        apply_path_prefix("packages/app", "../../.fallowrc.json"),
        ".fallowrc.json"
    );
    assert_eq!(
        apply_path_prefix("packages/app", "../shared.json"),
        "packages/shared.json"
    );
    assert_eq!(apply_path_prefix("", "../x.json"), "../x.json");
}
use crate::{CodeClimateIssueKind, CodeClimateLines, CodeClimateLocation};

fn category_for_rule(rule_id: &str) -> &'static str {
    match rule_id {
        "fallow/code-duplication" => "Duplication",
        "fallow/high-complexity" => "Health",
        "fallow/unused-dependency" => "Dependencies",
        _ => "Dead code",
    }
}

#[test]
fn command_title_names_each_analysis_command() {
    assert_eq!(command_title("dead-code"), "codebase report");
    assert_eq!(command_title("architecture"), "architecture report");
    assert_eq!(command_title("dupes"), "duplication report");
}

#[test]
fn ci_issues_carry_the_filesystem_path_of_an_encoded_codeclimate_path() {
    let typed = vec![CodeClimateIssue {
        kind: CodeClimateIssueKind::Issue,
        check_name: "fallow/high-complexity".to_owned(),
        description: "Function is complex".to_owned(),
        categories: vec!["Complexity".to_owned()],
        severity: CodeClimateSeverity::Major,
        fingerprint: "fp".to_owned(),
        location: CodeClimateLocation {
            path: "app/%5Bid%5D/page.tsx".to_owned(),
            lines: CodeClimateLines {
                begin: 7,
                end: None,
            },
        },
        other_locations: vec![CodeClimateLocation {
            path: "app/%5Blang%5D/peer.tsx".to_owned(),
            lines: CodeClimateLines {
                begin: 2,
                end: None,
            },
        }],
        owner: None,
        group: None,
        legacy_fingerprint: None,
        audit: None,
    }];
    let value = serde_json::to_value(&typed).expect("typed fixture serializes");

    for issues in [
        issues_from_codeclimate_issues(&typed),
        issues_from_codeclimate(&value),
    ] {
        assert_eq!(issues[0].path, "app/[id]/page.tsx");
        assert_eq!(issues[0].other_locations[0].path, "app/[lang]/peer.tsx");
    }
}

#[test]
fn typed_codeclimate_issues_extract_like_json_codeclimate() {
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
        .map(|(index, (severity, _))| CodeClimateIssue {
            kind: CodeClimateIssueKind::Issue,
            check_name: format!("fallow/rule-{index}"),
            description: format!("Finding {index}"),
            categories: vec!["Complexity".to_owned()],
            severity: *severity,
            fingerprint: format!("fp-{index}"),
            location: CodeClimateLocation {
                path: format!("src/{index}.ts"),
                lines: CodeClimateLines {
                    begin: u32::try_from(index + 1).expect("small fixture index"),
                    end: Some(u32::try_from(index + 3).expect("small fixture index")),
                },
            },
            other_locations: vec![CodeClimateLocation {
                path: format!("src/peer-{index}.ts"),
                lines: CodeClimateLines {
                    begin: 20,
                    end: Some(24),
                },
            }],
            owner: None,
            group: None,
            legacy_fingerprint: None,
            audit: None,
        })
        .collect::<Vec<_>>();
    let value = serde_json::to_value(&typed).expect("typed fixture serializes");

    assert_eq!(
        issues_from_codeclimate_issues(&typed),
        issues_from_codeclimate(&value)
    );
    let normalized = issues_from_codeclimate_issues(&typed);
    assert_eq!(normalized[0].end_line, Some(3));
    assert_eq!(normalized[0].other_locations[0].path, "src/peer-0.ts");
    assert_eq!(normalized[0].other_locations[0].line, 20);
    assert_eq!(normalized[0].other_locations[0].end_line, 24);
    let typed_labels = issues_from_codeclimate_issues(&typed)
        .into_iter()
        .map(|issue| issue.severity)
        .collect::<Vec<_>>();
    let expected_labels = severities
        .iter()
        .map(|(_, label)| (*label).to_owned())
        .collect::<Vec<_>>();
    assert_eq!(typed_labels, expected_labels);
}

#[test]
fn review_comment_renders_repository_prefixed_peer_ranges() {
    let issue = CiIssue {
        rule_id: "fallow/code-duplication".to_owned(),
        description: "11 lines repeat in 2 places (clone group dup:abcd1234)".to_owned(),
        severity: "minor".to_owned(),
        path: "src/a.ts".to_owned(),
        line: 5,
        end_line: Some(15),
        other_locations: vec![CiLocation {
            path: "src/b.ts".to_owned(),
            line: 30,
            end_line: 40,
        }],
        fingerprint: "instance-fingerprint".to_owned(),
        legacy_fingerprint: None,
        audit: None,
    };
    let comment = render_review_comment_for_group(&ReviewCommentRenderInput {
        provider: CiProvider::Gitlab,
        group: &[&issue],
        gitlab_diff_refs: None,
        diff_index: None,
        path_prefix: "packages/app",
        include_guidance: false,
        suggestion_block: &|_, _| None,
        guidance_block: &|_| None,
        docs_url_for_rule: &|_| None,
    });
    let ReviewComment::GitLab(comment) = comment else {
        panic!("expected GitLab comment");
    };

    assert_eq!(comment.position.new_path, "packages/app/src/a.ts");
    assert!(
        comment
            .body
            .contains("Also in: `packages/app/src/b.ts:30-40`")
    );
}

fn pr_comment_issue(rule_id: &str, description: &str, severity: &str, path: &str) -> CiIssue {
    CiIssue {
        rule_id: rule_id.to_owned(),
        description: description.to_owned(),
        severity: severity.to_owned(),
        path: path.to_owned(),
        line: 3,
        end_line: None,
        other_locations: Vec::new(),
        fingerprint: path.to_owned(),
        legacy_fingerprint: None,
        audit: None,
    }
}

fn dead_code_issue(line: u64, fingerprint: &str, legacy: Option<&str>) -> CiIssue {
    CiIssue {
        rule_id: "fallow/unused-export".to_owned(),
        description: "Export 'helper' is never imported by other modules".to_owned(),
        severity: "major".to_owned(),
        path: "src/lib.ts".to_owned(),
        line,
        end_line: None,
        other_locations: Vec::new(),
        fingerprint: fingerprint.to_owned(),
        legacy_fingerprint: legacy.map(str::to_owned),
        audit: None,
    }
}

fn github_comment(group: &[&CiIssue]) -> GitHubReviewComment {
    let comment = render_review_comment_for_group(&ReviewCommentRenderInput {
        provider: CiProvider::Github,
        group,
        gitlab_diff_refs: None,
        diff_index: None,
        path_prefix: "",
        include_guidance: false,
        suggestion_block: &|_, _| None,
        guidance_block: &|_| None,
        docs_url_for_rule: &|_| None,
    });
    let ReviewComment::GitHub(comment) = comment else {
        panic!("expected GitHub comment");
    };
    comment
}

/// A comment carries the stable fingerprint in a v3 marker, and the
/// legacy fingerprint on the side, so a thread with the v2 marker of an
/// older release still matches.
#[test]
fn review_comment_writes_a_v3_marker_and_keeps_the_legacy_fingerprint() {
    let issue = dead_code_issue(3, "0123456789abcdef", Some("fedcba9876543210"));

    let comment = github_comment(&[&issue]);

    assert!(
        comment
            .body
            .ends_with("<!-- fallow-fingerprint:v3: 0123456789abcdef -->"),
        "{}",
        comment.body
    );
    assert!(!comment.body.contains("fallow-fingerprint:v2:"));
    assert_eq!(comment.fingerprint, "0123456789abcdef");
    assert_eq!(
        comment.legacy_fingerprint.as_deref(),
        Some("fedcba9876543210")
    );
    let value = serde_json::to_value(&comment).expect("comment serializes");
    assert_eq!(value["legacy_fingerprint"], "fedcba9876543210");
}

/// A finding whose fingerprint did not change carries no legacy value,
/// and the wire shape has no `legacy_fingerprint` key.
#[test]
fn review_comment_omits_an_unchanged_legacy_fingerprint() {
    let issue = dead_code_issue(3, "0123456789abcdef", None);

    let comment = github_comment(&[&issue]);

    assert_eq!(comment.legacy_fingerprint, None);
    let value = serde_json::to_value(&comment).expect("comment serializes");
    assert!(value.get("legacy_fingerprint").is_none());
}

/// A merged comment gets the composite that the older release computed:
/// the legacy value of each constituent, or its fingerprint when it has
/// no legacy value.
#[test]
fn merged_review_comment_rebuilds_the_legacy_composite() {
    let moved = dead_code_issue(3, "0123456789abcdef", Some("fedcba9876543210"));
    let kept = dead_code_issue(3, "1111111111111111", None);

    let comment = github_comment(&[&moved, &kept]);

    assert_eq!(
        comment.fingerprint,
        composite_fingerprint(&["0123456789abcdef", "1111111111111111"])
    );
    assert_eq!(
        comment.legacy_fingerprint,
        Some(composite_fingerprint(&[
            "fedcba9876543210",
            "1111111111111111"
        ]))
    );
}

#[test]
fn pr_comment_titles_by_content_and_names_its_only_category() {
    let issues = vec![
        pr_comment_issue(
            "fallow/unresolved-import",
            "Import './x' could not be resolved",
            "major",
            "src/a.ts",
        ),
        pr_comment_issue(
            "fallow/unresolved-import",
            "Import './y' could not be resolved",
            "major",
            "src/b.ts",
        ),
    ];
    let body = render_pr_comment(&PrCommentRenderInput {
        command: "dead-code",
        provider: CiProvider::Github,
        issues: &issues,
        marker_id: "fallow-results".to_owned(),
        max_comments: 50,
        category_for_rule: &category_for_rule,
        trailing_section: None,
        docs_url_for_rule: &|_| None,
        status_note: None,
        layout: crate::PrCommentLayout::Default,
    });
    assert!(body.contains("### Quality gate failed\n"), "{body}");
    assert!(
        body.contains("Fallow codebase report, 2 findings: 2 errors."),
        "{body}"
    );
    assert!(body.contains("<summary>Dead code (2)</summary>"), "{body}");
}

#[test]
fn pr_comment_counts_by_severity_and_opens_a_section_per_category() {
    let issues = vec![
        pr_comment_issue(
            "fallow/unresolved-import",
            "Import './x' could not be resolved",
            "major",
            "src/a.ts",
        ),
        pr_comment_issue(
            "fallow/unused-dependency",
            "Package 'lodash' is never imported",
            "minor",
            "package.json",
        ),
    ];
    let body = render_pr_comment(&PrCommentRenderInput {
        command: "check",
        provider: CiProvider::Github,
        issues: &issues,
        marker_id: "fallow-results".to_owned(),
        max_comments: 50,
        category_for_rule: &category_for_rule,
        trailing_section: None,
        docs_url_for_rule: &|_| None,
        status_note: None,
        layout: crate::PrCommentLayout::Default,
    });
    assert!(body.contains("2 findings: 1 error, 1 warning."), "{body}");
    assert!(body.contains("<summary>Dead code (1)</summary>"), "{body}");
    assert!(
        body.contains("<summary>Dependencies (1)</summary>"),
        "{body}"
    );
}

fn layout_body(layout: crate::PrCommentLayout, note: Option<&str>) -> String {
    let issues = vec![
        pr_comment_issue(
            "fallow/unresolved-import",
            "Import './x' could not be resolved",
            "major",
            "src/a.ts",
        ),
        pr_comment_issue(
            "fallow/unused-dependency",
            "Package 'lodash' is never imported",
            "minor",
            "package.json",
        ),
    ];
    render_pr_comment(&PrCommentRenderInput {
        command: "check",
        provider: CiProvider::Github,
        issues: &issues,
        marker_id: "fallow-results".to_owned(),
        max_comments: 50,
        category_for_rule: &category_for_rule,
        trailing_section: Some("#### Mutation testing"),
        docs_url_for_rule: &|rule| {
            (rule == "fallow/unused-dependency")
                .then(|| "https://fallow.tools/docs/deps/".to_owned())
        },
        status_note: note,
        layout,
    })
}

#[test]
fn default_layout_links_rules_and_quotes_names_as_code() {
    let body = layout_body(crate::PrCommentLayout::Default, None);
    assert!(
        body.contains(
            "| warning | [`fallow/unused-dependency`](https://fallow.tools/docs/deps/) | `package.json:3` | Package `lodash` is never imported |"
        ),
        "{body}"
    );
    assert!(
        body.contains("| error | `fallow/unresolved-import` | `src/a.ts:3` | Import `./x` could not be resolved |"),
        "{body}"
    );
    assert!(body.contains("<details>\n"), "{body}");
}

#[test]
fn the_status_note_sits_under_the_verdict_and_before_the_sections() {
    let body = layout_body(crate::PrCommentLayout::Default, Some("Gates: failed x."));
    let note = body.find("> Gates: failed x.").expect("note");
    let first_section = body.find("<details>").expect("section");
    let footer = body.find("Generated by fallow.").expect("footer");
    assert!(note < first_section && first_section < footer, "{body}");
    assert!(body.ends_with("Generated by fallow."), "{body}");
}

#[test]
fn each_layout_renders_its_own_parts() {
    let details = layout_body(crate::PrCommentLayout::Details, None);
    assert!(details.contains("<details open>"), "{details}");

    let compact = layout_body(crate::PrCommentLayout::Compact, None);
    assert!(!compact.contains("<details"), "{compact}");
    assert!(
        compact.contains("| Section | Errors | Warnings |"),
        "{compact}"
    );
    assert!(compact.contains("| Dead code | 1 | 0 |"), "{compact}");
    assert!(compact.contains("#### Mutation testing"), "{compact}");

    let gate_only = layout_body(crate::PrCommentLayout::GateOnly, Some("Gates: failed x."));
    assert!(!gate_only.contains("<details"), "{gate_only}");
    assert!(!gate_only.contains("| Section"), "{gate_only}");
    assert!(!gate_only.contains("#### Mutation testing"), "{gate_only}");
    assert!(gate_only.contains("> Gates: failed x."), "{gate_only}");
    assert!(
        gate_only.contains("2 findings: 1 error, 1 warning."),
        "{gate_only}"
    );
}

#[test]
fn the_check_run_title_repeats_the_comment_verdict() {
    let issues = vec![pr_comment_issue("fallow/a", "x", "minor", "src/a.ts")];
    assert_eq!(pr_verdict_title(&issues, None), "Review needed: 1 warning");
    assert_eq!(pr_verdict_title(&[], None), "Quality gate passed");
    assert_eq!(
        pr_verdict_title(&[], Some(ReviewCheckConclusion::Failure)),
        "Quality gate failed"
    );
}

#[test]
fn a_capped_table_shows_errors_before_warnings_and_reports_the_total() {
    let issues = [
        pr_comment_issue("fallow/a", "first warning", "minor", "src/a.ts"),
        pr_comment_issue("fallow/a", "second warning", "minor", "src/b.ts"),
        pr_comment_issue("fallow/a", "last error", "major", "src/c.ts"),
    ];
    let body = render_pr_comment(&PrCommentRenderInput {
        command: "check",
        provider: CiProvider::Github,
        issues: &issues,
        marker_id: "fallow-results".to_owned(),
        max_comments: 2,
        category_for_rule: &category_for_rule,
        trailing_section: None,
        docs_url_for_rule: &|_| None,
        status_note: None,
        layout: crate::PrCommentLayout::Default,
    });
    assert!(body.contains("last error"), "{body}");
    assert!(body.contains("first warning"), "{body}");
    assert!(!body.contains("second warning"), "{body}");
    assert!(
        body.contains("The table shows 2 of 3 findings. Run fallow locally to see each finding."),
        "{body}"
    );
}

#[test]
fn a_one_line_range_names_the_line_once() {
    assert_eq!(line_range("a.ts", 3, 3), "a.ts:3");
    assert_eq!(line_range("a.ts", 3, 9), "a.ts:3-9");
}

#[test]
fn the_tests_section_comes_after_the_registered_sections_and_before_other() {
    let categories = |rule_id: &str| -> &'static str {
        match rule_id {
            "fallow/mutation-survived" => "Tests",
            "fallow/unregistered" => "Other",
            _ => "Suppressions",
        }
    };
    let issues = [
        pr_comment_issue("fallow/unregistered", "x", "minor", "src/c.ts"),
        pr_comment_issue("fallow/mutation-survived", "y", "minor", "src/b.ts"),
        pr_comment_issue("fallow/stale-suppression", "z", "minor", "src/a.ts"),
    ];
    let refs: Vec<&CiIssue> = issues.iter().collect();
    let order: Vec<&str> = group_by_category(&refs, &categories)
        .into_iter()
        .map(|(category, _)| category)
        .collect();
    assert_eq!(order, ["Suppressions", "Tests", "Other"]);
}

#[test]
fn pr_comment_empty_state_speaks_the_provider_language() {
    let github = render_pr_comment(&PrCommentRenderInput {
        command: "dead-code",
        provider: CiProvider::Github,
        issues: &[],
        marker_id: "fallow-results".to_owned(),
        max_comments: 50,
        category_for_rule: &category_for_rule,
        trailing_section: None,
        docs_url_for_rule: &|_| None,
        status_note: None,
        layout: crate::PrCommentLayout::Default,
    });
    let gitlab = render_pr_comment(&PrCommentRenderInput {
        command: "dead-code",
        provider: CiProvider::Gitlab,
        issues: &[],
        marker_id: "fallow-results".to_owned(),
        max_comments: 50,
        category_for_rule: &category_for_rule,
        trailing_section: None,
        docs_url_for_rule: &|_| None,
        status_note: None,
        layout: crate::PrCommentLayout::Default,
    });
    assert!(
        github.contains("no findings for this pull request."),
        "{github}"
    );
    assert!(
        gitlab.contains("no findings for this merge request."),
        "{gitlab}"
    );
    assert!(
        github.starts_with("<!-- fallow-id: fallow-results -->\n"),
        "{github}"
    );
    assert!(github.contains("Generated by fallow."), "{github}");
}

#[test]
fn summary_label_foreshadows_truncation() {
    assert_eq!(
        summary_label("Duplication", 160, 50),
        "Duplication (160, showing 50)"
    );
    assert_eq!(summary_label("Health", 12, 50), "Health (12)");
    assert_eq!(summary_label("Dependencies", 50, 50), "Dependencies (50)");
}

#[test]
fn is_project_level_rule_covers_config_anchored_dependency_findings() {
    for rule_id in PROJECT_LEVEL_RULE_IDS {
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
        "fallow/unused-store-member",
        "fallow/unused-namespace-member",
        "fallow/unused-protected-class-member",
        "fallow/namespace-escape",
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
        "fallow/high-complexity",
        "fallow/high-crap-score",
    ] {
        assert!(
            !is_project_level_rule(rule_id),
            "{rule_id} must NOT be project-level"
        );
    }
}

#[test]
fn pr_comment_trailing_section_renders_before_the_footer() {
    let body = render_pr_comment(&PrCommentRenderInput {
        command: "check",
        provider: CiProvider::Github,
        issues: &[],
        marker_id: "fallow-results".to_owned(),
        max_comments: 50,
        category_for_rule: &category_for_rule,
        trailing_section: Some("\n## Unmatched config patterns\n\n- `@typo/*`"),
        docs_url_for_rule: &|_| None,
        status_note: None,
        layout: crate::PrCommentLayout::Default,
    });
    assert!(
        body.ends_with("\n\n## Unmatched config patterns\n\n- `@typo/*`\n\nGenerated by fallow."),
        "{body}"
    );
}
