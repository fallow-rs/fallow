use fallow_config::{PartialRulesConfig, Severity};
use fallow_types::results::SuppressionOrigin;

use super::common::{
    copy_fixture_tree, create_config, create_config_with_overrides, create_config_with_rules,
    create_production_config, fixture_path,
};

/// Issue #3825: an `unused-export` suppression on an export that only a test
/// file imports is needed under `--production`, because production mode
/// excludes the test. The run without `--production` must not report it stale.
#[test]
fn suppression_needed_only_in_production_is_not_stale() {
    let root = fixture_path("stale-suppression-production-only");
    let results =
        fallow_core::analyze(&create_config(root.clone())).expect("analysis should succeed");

    let stale_lines: Vec<u32> = results
        .stale_suppressions
        .iter()
        .filter(|s| s.path.ends_with("src/math.ts"))
        .map(|s| s.line)
        .collect();
    assert!(
        !stale_lines.contains(&1),
        "suppression for the test-only export must not be stale, found: {stale_lines:?}"
    );
    assert!(
        stale_lines.contains(&10),
        "suppression for an export that production code uses must stay stale, found: {stale_lines:?}"
    );
    assert!(
        results
            .stale_suppressions
            .iter()
            .any(|s| s.path.ends_with("src/exposed.ts") && s.line == 1),
        "suppression for an export that the package entry re-exports must stay stale"
    );

    let production = fallow_core::analyze(&create_production_config(root))
        .expect("production analysis should succeed");
    assert!(
        !production
            .stale_suppressions
            .iter()
            .any(|s| s.path.ends_with("src/math.ts") && s.line == 1),
        "suppression for the test-only export must not be stale under production mode"
    );
}

/// Issue #3962: an `unused-enum-member` suppression on a member that only a
/// test file reads is needed under `--production`. The run without
/// `--production` must not report it stale.
#[test]
fn enum_member_suppression_needed_only_in_production_is_not_stale() {
    let root = fixture_path("stale-suppression-production-only");
    let results =
        fallow_core::analyze(&create_config(root.clone())).expect("analysis should succeed");

    let stale_lines: Vec<u32> = results
        .stale_suppressions
        .iter()
        .filter(|s| s.path.ends_with("src/kind.ts"))
        .map(|s| s.line)
        .collect();
    assert!(
        !stale_lines.contains(&2),
        "suppression for the test-only enum member must not be stale, found: {stale_lines:?}"
    );
    assert!(
        stale_lines.contains(&5),
        "suppression for an enum member that production code reads must stay stale, found: {stale_lines:?}"
    );

    let production = fallow_core::analyze(&create_production_config(root))
        .expect("production analysis should succeed");
    let production_stale: Vec<u32> = production
        .stale_suppressions
        .iter()
        .filter(|s| s.path.ends_with("src/kind.ts"))
        .map(|s| s.line)
        .collect();
    assert!(
        !production_stale.contains(&2),
        "suppression for the test-only enum member must not be stale under production mode, found: {production_stale:?}"
    );
    assert!(
        production
            .unused_enum_members
            .iter()
            .all(|m| m.member.member_name != "A"),
        "production mode must consume the suppression for the test-only enum member"
    );
}

/// Stale suppression lines in `file` of the members fixture, without and with
/// `--production`.
fn production_only_member_stale_lines(file: &str) -> (Vec<u32>, Vec<u32>) {
    let root = fixture_path("stale-suppression-production-only-members");
    let lines = |results: fallow_core::results::AnalysisResults| -> Vec<u32> {
        results
            .stale_suppressions
            .iter()
            .filter(|s| s.path.ends_with(file))
            .map(|s| s.line)
            .collect()
    };
    let default =
        fallow_core::analyze(&create_config(root.clone())).expect("analysis should succeed");
    let production = fallow_core::analyze(&create_production_config(root))
        .expect("production analysis should succeed");
    (lines(default), lines(production))
}

/// An `unused-class-member` suppression on a method that only a test file
/// calls is needed under `--production`. The run without `--production` must
/// not report it stale.
#[test]
fn class_member_suppression_needed_only_in_production_is_not_stale() {
    let (default, production) = production_only_member_stale_lines("src/counter.ts");
    assert!(
        !default.contains(&2),
        "suppression for the test-only class member must not be stale, found: {default:?}"
    );
    assert!(
        default.contains(&5),
        "suppression for a class member that production code calls must stay stale, found: {default:?}"
    );
    assert!(
        !production.contains(&2),
        "suppression for the test-only class member must not be stale under production mode, found: {production:?}"
    );
}

/// A class member suppression in a file that only a test reaches stays stale.
/// Production mode reports that file as unused and never scans its members.
#[test]
fn class_member_suppression_in_test_only_reachable_file_stays_stale() {
    let (default, _) = production_only_member_stale_lines("src/gauge.ts");
    assert!(
        default.contains(&2),
        "suppression in a file that only a test reaches must stay stale, found: {default:?}"
    );
}

/// An `unused-store-member` suppression on a store member that only a test
/// file reads is needed under `--production`. The run without `--production`
/// must not report it stale.
#[test]
fn store_member_suppression_needed_only_in_production_is_not_stale() {
    let (default, production) = production_only_member_stale_lines("src/store.ts");
    assert!(
        !default.contains(&10),
        "suppression for the test-only store member must not be stale, found: {default:?}"
    );
    assert!(
        default.contains(&12),
        "suppression for a store member that production code reads must stay stale, found: {default:?}"
    );
    assert!(
        !production.contains(&10),
        "suppression for the test-only store member must not be stale under production mode, found: {production:?}"
    );
}

#[test]
fn stale_next_line_suppression_on_used_export() {
    let root = fixture_path("stale-suppressions");
    let config = create_config(root);
    let results = fallow_core::analyze(&config).expect("analysis should succeed");

    let stale_comments: Vec<_> = results
        .stale_suppressions
        .iter()
        .filter(|s| matches!(&s.origin, SuppressionOrigin::Comment { .. }))
        .collect();

    assert!(
        stale_comments
            .iter()
            .any(|s| s.path.ends_with("utils.ts")
                && matches!(&s.origin, SuppressionOrigin::Comment { issue_kind: Some(k), .. } if k == "unused-export")
                && s.line == 2),
        "Expected stale suppression for usedHelper at utils.ts:2, found: {stale_comments:?}"
    );
}

#[test]
fn active_suppression_not_reported_stale() {
    let root = fixture_path("stale-suppressions");
    let config = create_config(root);
    let results = fallow_core::analyze(&config).expect("analysis should succeed");

    let stale_for_unused_helper = results.stale_suppressions.iter().any(|s| {
        s.path.ends_with("utils.ts") && s.line == 6 // comment_line of the suppression for unusedHelper
    });

    assert!(
        !stale_for_unused_helper,
        "Suppression for unusedHelper should NOT be stale (export is genuinely unused)"
    );
}

#[test]
fn same_file_value_dependency_suppression_not_reported_stale() {
    let root = fixture_path("stale-suppressions");
    let config = create_config(root);
    let results = fallow_core::analyze(&config).expect("analysis should succeed");

    let stale_for_local_only_helper = results
        .stale_suppressions
        .iter()
        .any(|s| s.path.ends_with("utils.ts") && s.line == 10);

    assert!(
        !stale_for_local_only_helper,
        "Suppression for localOnlyHelper should NOT be stale when it suppresses an export used only by another same-file export"
    );
}

#[test]
fn stale_blanket_suppression() {
    let root = fixture_path("stale-suppressions");
    let config = create_config(root);
    let results = fallow_core::analyze(&config).expect("analysis should succeed");

    let stale_blanket = results.stale_suppressions.iter().any(|s| {
        s.path.ends_with("utils.ts")
            && matches!(
                &s.origin,
                SuppressionOrigin::Comment {
                    issue_kind: None,
                    ..
                }
            )
    });

    assert!(
        stale_blanket,
        "Blanket suppression on anotherUsedExport should be stale (no issues on next line)"
    );
}

#[test]
fn stale_file_level_suppression() {
    let root = fixture_path("stale-suppressions");
    let config = create_config(root);
    let results = fallow_core::analyze(&config).expect("analysis should succeed");

    let stale_file_level = results.stale_suppressions.iter().any(|s| {
        s.path.ends_with("file-level.ts")
            && matches!(
                &s.origin,
                SuppressionOrigin::Comment {
                    is_file_level: true,
                    issue_kind: Some(k),
                    ..
                } if k == "unused-file"
            )
    });

    assert!(
        stale_file_level,
        "File-level unused-file suppression should be stale (file is reachable)"
    );
}

#[test]
fn expected_unused_tag_stale_when_used() {
    let root = fixture_path("stale-suppressions");
    let config = create_config(root);
    let results = fallow_core::analyze(&config).expect("analysis should succeed");

    let stale_tag = results.stale_suppressions.iter().any(|s| {
        s.path.ends_with("expected-unused.ts")
            && matches!(
                &s.origin,
                SuppressionOrigin::JsdocTag { export_name, .. } if export_name == "usedExport"
            )
    });

    assert!(
        stale_tag,
        "usedExport with @expected-unused should be stale (it IS used)"
    );
}

#[test]
fn expected_unused_tag_not_stale_when_unused() {
    let root = fixture_path("stale-suppressions");
    let config = create_config(root);
    let results = fallow_core::analyze(&config).expect("analysis should succeed");

    let stale_for_genuinely_unused = results.stale_suppressions.iter().any(|s| {
        s.path.ends_with("expected-unused.ts")
            && matches!(
                &s.origin,
                SuppressionOrigin::JsdocTag { export_name, .. } if export_name == "genuinelyUnused"
            )
    });

    assert!(
        !stale_for_genuinely_unused,
        "genuinelyUnused with @expected-unused should NOT be stale (export is genuinely unused)"
    );
}

#[test]
fn expected_unused_not_in_unused_exports() {
    let root = fixture_path("stale-suppressions");
    let config = create_config(root);
    let results = fallow_core::analyze(&config).expect("analysis should succeed");

    let expected_unused_in_results: Vec<_> = results
        .unused_exports
        .iter()
        .filter(|e| e.export.path.ends_with("expected-unused.ts"))
        .collect();

    assert!(
        expected_unused_in_results.is_empty(),
        "@expected-unused exports should never appear in unused_exports: {expected_unused_in_results:?}"
    );
}

#[test]
fn suppression_reasons_default_to_optional() {
    let root = fixture_path("suppression-reasons");
    let config = create_config(root);
    let results = fallow_core::analyze(&config).expect("analysis should succeed");

    let missing_reason_findings: Vec<_> = results
        .stale_suppressions
        .iter()
        .filter(|s| s.missing_reason)
        .collect();

    assert!(
        missing_reason_findings.is_empty(),
        "missing reasons should not report unless the rule is enabled: {missing_reason_findings:?}"
    );
}

#[test]
fn require_suppression_reason_reports_reasonless_directive() {
    let root = fixture_path("suppression-reasons");
    let config = create_config_with_rules(root, |rules| {
        rules.require_suppression_reason = Severity::Error;
    });
    let results = fallow_core::analyze(&config).expect("analysis should succeed");

    let missing_reason_findings: Vec<_> = results
        .stale_suppressions
        .iter()
        .filter(|s| s.missing_reason)
        .collect();

    assert_eq!(
        missing_reason_findings.len(),
        2,
        "the reasonless fallow-ignore directive and @expected-unused tag should report: {missing_reason_findings:?}"
    );
    let finding = missing_reason_findings
        .iter()
        .find(|s| s.line == 4)
        .expect("reasonless fallow-ignore directive should report");
    assert!(finding.path.ends_with("reasoned.ts"));
    assert_eq!(finding.explanation(), "suppression is missing a reason");
    assert!(
        matches!(
            &finding.origin,
            SuppressionOrigin::Comment {
                issue_kind: Some(kind),
                reason: None,
                ..
            } if kind == "unused-export"
        ),
        "missing-reason finding should preserve the suppression kind: {finding:?}"
    );

    let jsdoc = missing_reason_findings
        .iter()
        .find(|s| s.line == 11)
        .expect("reasonless @expected-unused tag should report");
    assert!(
        matches!(
            &jsdoc.origin,
            SuppressionOrigin::JsdocTag {
                export_name,
                reason: None,
            } if export_name == "expectedUnusedMissingReason"
        ),
        "missing-reason finding should preserve the JSDoc export name: {jsdoc:?}"
    );
}

#[test]
fn reasoned_suppressions_surface_reason_metadata() {
    let root = fixture_path("suppression-reasons");
    let config = create_config_with_rules(root, |rules| {
        rules.require_suppression_reason = Severity::Warn;
    });
    let results = fallow_core::analyze(&config).expect("analysis should succeed");

    let active_reason = results
        .active_suppressions
        .iter()
        .find(|s| s.kind.as_deref() == Some("unused-export") && s.reason.is_some())
        .and_then(|s| s.reason.as_deref());

    assert_eq!(active_reason, Some("public compatibility export"));
}

#[test]
fn total_stale_suppressions_count() {
    let root = fixture_path("stale-suppressions");
    let config = create_config(root);
    let results = fallow_core::analyze(&config).expect("analysis should succeed");

    assert!(
        results.stale_suppressions.len() >= 4,
        "Expected at least 4 stale suppressions on this fixture; found {}: {:?}",
        results.stale_suppressions.len(),
        results
            .stale_suppressions
            .iter()
            .map(|s| format!("{}:{}", s.path.display(), s.line))
            .collect::<Vec<_>>()
    );
}

#[test]
fn issue_449_known_kind_suppresses_alongside_unknown_token() {
    let root = fixture_path("issue-449-unknown-kind");
    let config = create_config(root);
    let results = fallow_core::analyze(&config).expect("analysis should succeed");

    let secret_flagged = results
        .unused_exports
        .iter()
        .any(|e| e.export.path.ends_with("utils.ts") && e.export.export_name == "secret");
    assert!(
        !secret_flagged,
        "`unused-export` token in `// fallow-ignore-next-line unused-export, complexity-typo` must still suppress `secret`. \
         unused_exports: {:?}",
        results
            .unused_exports
            .iter()
            .map(|e| format!("{}:{}", e.export.path.display(), e.export.export_name))
            .collect::<Vec<_>>()
    );
}

#[test]
fn issue_449_unknown_token_surfaces_as_stale_with_kind_known_false() {
    let root = fixture_path("issue-449-unknown-kind");
    let config = create_config(root);
    let results = fallow_core::analyze(&config).expect("analysis should succeed");

    let unknown_findings: Vec<_> = results
        .stale_suppressions
        .iter()
        .filter(|s| {
            matches!(
                &s.origin,
                SuppressionOrigin::Comment {
                    kind_known: false,
                    ..
                }
            )
        })
        .collect();

    let tokens: Vec<String> = unknown_findings
        .iter()
        .filter_map(|s| match &s.origin {
            SuppressionOrigin::Comment {
                issue_kind: Some(k),
                ..
            } => Some(k.clone()),
            _ => None,
        })
        .collect();
    assert!(
        tokens.iter().any(|t| t == "complexity-typo"),
        "expected `complexity-typo` to surface as an unknown suppression token. tokens: {tokens:?}"
    );
    assert!(
        tokens.iter().any(|t| t == "typo-only"),
        "expected `typo-only` to surface as an unknown suppression token. tokens: {tokens:?}"
    );
}

#[test]
fn issue_449_unknown_token_explanation_carries_next_step_copy() {
    let root = fixture_path("issue-449-unknown-kind");
    let config = create_config(root);
    let results = fallow_core::analyze(&config).expect("analysis should succeed");

    let complexity_typo = results
        .stale_suppressions
        .iter()
        .find(|s| {
            matches!(
                &s.origin,
                SuppressionOrigin::Comment {
                    issue_kind: Some(k),
                    kind_known: false,
                    ..
                } if k == "complexity-typo"
            )
        })
        .expect("expected complexity-typo unknown suppression to be present");

    let explanation = complexity_typo.explanation();
    assert!(
        explanation.contains("not a recognized fallow issue kind"),
        "unknown-kind explanation must say so explicitly. Got: {explanation}"
    );
    assert!(
        explanation.contains("Other tokens on this line still apply"),
        "explanation must reassure the user that sibling tokens still work. Got: {explanation}"
    );
}

#[test]
fn issue_449_close_typo_explanation_includes_levenshtein_hint() {
    let root = fixture_path("issue-449-unknown-kind");
    let config = create_config(root);
    let results = fallow_core::analyze(&config).expect("analysis should succeed");

    let unsed_export = results
        .stale_suppressions
        .iter()
        .find(|s| {
            matches!(
                &s.origin,
                SuppressionOrigin::Comment {
                    issue_kind: Some(k),
                    kind_known: false,
                    ..
                } if k == "unsed-export"
            )
        })
        .expect("expected unsed-export unknown suppression to be present");

    let explanation = unsed_export.explanation();
    assert!(
        explanation.contains("Did you mean 'unused-export'?"),
        "explanation should surface the Levenshtein hint for a close typo. Got: {explanation}"
    );
}

/// utils.ts in the stale-suppressions fixture has
/// `// fallow-ignore-next-line unused-export` on the USED export `usedHelper`.
/// Today (rule ON) this surfaces as stale because the detector runs, the
/// export is referenced, the suppression never matches, and find_stale flags
/// it. With `rules.unused-exports = "off"` the detector skips emission
/// entirely; the suppression documents intentional dormancy and must NOT
/// surface as stale. See issue #482.
#[test]
fn stale_skipped_when_kind_severity_off() {
    let root = fixture_path("stale-suppressions");
    let config = create_config_with_rules(root, |r| {
        r.unused_exports = Severity::Off;
    });
    let results = fallow_core::analyze(&config).expect("analysis should succeed");

    let stale_for_used_helper = results.stale_suppressions.iter().any(|s| {
        s.path.ends_with("utils.ts")
            && matches!(
                &s.origin,
                SuppressionOrigin::Comment {
                    issue_kind: Some(k),
                    ..
                } if k == "unused-export"
            )
    });

    assert!(
        !stale_for_used_helper,
        "expected no stale-suppression for `// fallow-ignore-next-line unused-export` \
         when rules.unused-exports is OFF. Got: {:?}",
        results.stale_suppressions
    );
}

/// Verifies the BLANKET case is unaffected: `// fallow-ignore-next-line`
/// (no kind) is not anchored to any specific dormant rule, so "nothing
/// matched" still means genuinely stale, even when sibling kinds are OFF.
#[test]
fn blanket_marker_still_stale_when_other_kinds_off() {
    let root = fixture_path("stale-suppressions");
    let config = create_config_with_rules(root, |r| {
        r.unused_exports = Severity::Off;
    });
    let results = fallow_core::analyze(&config).expect("analysis should succeed");

    let stale_blanket = results.stale_suppressions.iter().any(|s| {
        s.path.ends_with("utils.ts")
            && matches!(
                &s.origin,
                SuppressionOrigin::Comment {
                    issue_kind: None,
                    ..
                }
            )
    });

    assert!(
        stale_blanket,
        "blanket suppression should still surface as stale when the kind list is empty"
    );
}

/// Per-file `overrides.rules` must compose with the OFF-severity skip: a
/// marker that is stale under the project-level rules can be exempted by
/// a path-scoped override flipping the kind to OFF, and other files where
/// the override does not match continue to surface stale findings.
#[test]
fn stale_respects_per_file_override_off() {
    let root = fixture_path("stale-suppressions");
    let config = create_config_with_overrides(
        root,
        vec![(
            "**/utils.ts",
            PartialRulesConfig {
                unused_exports: Some(Severity::Off),
                ..Default::default()
            },
        )],
    );
    let results = fallow_core::analyze(&config).expect("analysis should succeed");

    let stale_for_utils_unused_export = results.stale_suppressions.iter().any(|s| {
        s.path.ends_with("utils.ts")
            && matches!(
                &s.origin,
                SuppressionOrigin::Comment {
                    issue_kind: Some(k),
                    ..
                } if k == "unused-export"
            )
    });

    assert!(
        !stale_for_utils_unused_export,
        "utils.ts is covered by an override turning unused-exports OFF; \
         no stale-suppression should be emitted for that kind. \
         Got: {:?}",
        results.stale_suppressions
    );

    let stale_for_file_level = results.stale_suppressions.iter().any(|s| {
        s.path.ends_with("file-level.ts")
            && matches!(
                &s.origin,
                SuppressionOrigin::Comment {
                    issue_kind: Some(k),
                    ..
                } if k == "unused-file"
            )
    });

    assert!(
        stale_for_file_level,
        "file-level.ts is not covered by the override; its unused-file marker should still be stale"
    );
}

type FindingLocator = fn(&fallow_core::results::AnalysisResults) -> Vec<(std::path::PathBuf, u32)>;

type ConfigBuilder = fn(std::path::PathBuf) -> fallow_config::ResolvedConfig;

/// Copy `fixture`, put a `<directive> <token>` comment above the first
/// finding that `locate` returns, and analyze the copy again.
fn analyze_with_suppression(
    fixture: &str,
    directive: &str,
    token: &str,
    locate: FindingLocator,
) -> fallow_core::results::AnalysisResults {
    analyze_with_suppression_using(fixture, directive, token, create_config, locate)
}

/// Like [`analyze_with_suppression`], with a config from `config` for rules
/// that are off by default.
fn analyze_with_suppression_using(
    fixture: &str,
    directive: &str,
    token: &str,
    config: ConfigBuilder,
    locate: FindingLocator,
) -> fallow_core::results::AnalysisResults {
    let dir = tempfile::tempdir().expect("create temp dir");
    let root = dir.path().canonicalize().expect("canonicalize temp dir");
    copy_fixture_tree(&fixture_path(fixture), &root);

    let before = fallow_core::analyze(&config(root.clone())).expect("analysis should succeed");
    let (path, line) = locate(&before)
        .into_iter()
        .next()
        .unwrap_or_else(|| panic!("{fixture}: expected a {token} finding before suppression"));

    let source = std::fs::read_to_string(&path).expect("read finding file");
    let mut lines: Vec<&str> = source.lines().collect();
    let comment = format!("// {directive} {token}");
    lines.insert(line as usize - 1, &comment);
    std::fs::write(&path, format!("{}\n", lines.join("\n"))).expect("write suppressed file");

    let after = fallow_core::analyze(&config(root)).expect("analysis should succeed");
    let moved = (path.clone(), line + 1);
    assert!(
        !locate(&after).contains(&moved),
        "{fixture}: the {directive} {token} suppression must drop the finding at {}:{}",
        path.display(),
        line + 1
    );
    assert!(
        !after.stale_suppressions.iter().any(|s| matches!(
            &s.origin,
            SuppressionOrigin::Comment { issue_kind: Some(k), .. } if k == token
        )),
        "{fixture}: the consumed {directive} {token} suppression must not be stale: {:?}",
        after.stale_suppressions
    );
    after
}

#[test]
fn component_event_suppressions_drop_the_finding_and_are_not_stale() {
    for directive in ["fallow-ignore-next-line", "fallow-ignore-file"] {
        analyze_with_suppression(
            "unused-component-emit",
            directive,
            "unused-component-emit",
            |r| {
                r.unused_component_emits
                    .iter()
                    .map(|f| (f.emit.path.clone(), f.emit.line))
                    .collect()
            },
        );
        analyze_with_suppression("svelte-dead-event", directive, "unused-svelte-event", |r| {
            r.unused_svelte_events
                .iter()
                .map(|f| (f.event.path.clone(), f.event.line))
                .collect()
        });
        analyze_with_suppression(
            "angular-unused-component-io",
            directive,
            "unused-component-input",
            |r| {
                r.unused_component_inputs
                    .iter()
                    .map(|f| (f.input.path.clone(), f.input.line))
                    .collect()
            },
        );
        analyze_with_suppression(
            "angular-unused-component-io",
            directive,
            "unused-component-output",
            |r| {
                r.unused_component_outputs
                    .iter()
                    .map(|f| (f.output.path.clone(), f.output.line))
                    .collect()
            },
        );
    }
}

#[test]
fn component_prop_suppressions_drop_the_finding_and_are_not_stale() {
    for directive in ["fallow-ignore-next-line", "fallow-ignore-file"] {
        analyze_with_suppression(
            "unused-react-prop",
            directive,
            "unused-component-prop",
            |r| {
                r.unused_component_props
                    .iter()
                    .map(|f| (f.prop.path.clone(), f.prop.line))
                    .collect()
            },
        );
        analyze_with_suppression_using(
            "prop-drilling",
            directive,
            "prop-drilling",
            |root| {
                let mut config = create_config(root);
                config.rules.prop_drilling = Severity::Warn;
                config
            },
            |r| {
                r.prop_drilling_chains
                    .iter()
                    .filter_map(|f| f.chain.hops.first())
                    .map(|source| (source.file.clone(), source.line))
                    .collect()
            },
        );
        analyze_with_suppression_using(
            "thin-wrapper",
            directive,
            "thin-wrapper",
            |root| {
                let mut config = create_config(root);
                config.rules.thin_wrapper = Severity::Warn;
                config
            },
            |r| {
                r.thin_wrappers
                    .iter()
                    .map(|f| (f.wrapper.file.clone(), f.wrapper.line))
                    .collect()
            },
        );
        analyze_with_suppression_using(
            "duplicate-prop-shape",
            directive,
            "duplicate-prop-shape",
            |root| {
                let mut config = create_config(root);
                config.rules.duplicate_prop_shape = Severity::Warn;
                config
            },
            |r| {
                r.duplicate_prop_shapes
                    .iter()
                    .map(|f| (f.shape.file.clone(), f.shape.line))
                    .collect()
            },
        );
    }
}

/// Issue #5164: a stale next-line marker names the kind that fallow found on
/// the next line, and says when the next line is blank.
#[test]
fn stale_next_line_marker_explains_the_next_line() {
    let root = fixture_path("stale-suppression-hints");
    let results = fallow_core::analyze(&create_config(root)).expect("analysis should succeed");
    let explanation = |line: u32| -> String {
        results
            .stale_suppressions
            .iter()
            .find(|s| s.path.ends_with("src/reexp.ts") && s.line == line)
            .map_or_else(
                || panic!("no stale suppression on line {line}"),
                fallow_types::results::StaleSuppression::explanation,
            )
    };

    let wrong_kind = explanation(1);
    assert!(
        wrong_kind.contains("unused-type")
            && wrong_kind.contains("fallow-ignore-next-line unused-type"),
        "the message must name the kind on the next line: {wrong_kind}"
    );

    let blank = explanation(5);
    assert!(
        blank.contains("the next line is blank"),
        "the message must say that the next line is blank: {blank}"
    );

    assert_eq!(
        explanation(9),
        "no unused-type issue found on the next line",
        "a marker with no other finding on the next line keeps the plain message"
    );
}

/// Write a small project whose entry `a.ts` uses the export of `b.ts`, and
/// analyze it.
fn analyze_marked_project(b_source: &str) -> fallow_core::results::AnalysisResults {
    analyze_marked_project_with(b_source, create_config)
}

/// Like [`analyze_marked_project`], with a config from `config`.
fn analyze_marked_project_with(
    b_source: &str,
    config: impl FnOnce(std::path::PathBuf) -> fallow_config::ResolvedConfig,
) -> fallow_core::results::AnalysisResults {
    let dir = tempfile::tempdir().expect("create temp dir");
    let root = dir.path().canonicalize().expect("canonicalize temp dir");
    std::fs::write(root.join("package.json"), r#"{"name":"i","main":"a.ts"}"#)
        .expect("write package.json");
    std::fs::write(
        root.join("a.ts"),
        "import { x } from \"./b\";\nconsole.log(x);\n",
    )
    .expect("write a.ts");
    std::fs::write(root.join("b.ts"), b_source).expect("write b.ts");
    fallow_core::analyze(&config(root)).expect("analysis should succeed")
}

/// The comment token of each stale suppression in `b.ts`, with its line.
fn stale_in_b(results: &fallow_core::results::AnalysisResults) -> Vec<(u32, Option<String>)> {
    let mut stale = results
        .stale_suppressions
        .iter()
        .filter(|s| s.path.ends_with("b.ts"))
        .map(|s| match &s.origin {
            SuppressionOrigin::Comment { issue_kind, .. } => (s.line, issue_kind.clone()),
            SuppressionOrigin::JsdocTag { .. } => (s.line, None),
        })
        .collect::<Vec<_>>();
    stale.sort();
    stale
}

/// Issue #5580: the `suppress-line` action of a stale-suppression finding
/// gives a `stale-suppression` comment. That comment hides the finding, and
/// the comment itself is never stale.
#[test]
fn stale_suppression_comment_hides_the_stale_finding() {
    let plain =
        analyze_marked_project("// fallow-ignore-next-line unused-export\nexport const x = 1;\n");
    assert_eq!(
        stale_in_b(&plain),
        vec![(1, Some("unused-export".to_string()))],
        "the unused-export marker on a used export must be stale"
    );

    let hidden = analyze_marked_project(
        "// fallow-ignore-next-line stale-suppression\n// fallow-ignore-next-line unused-export\nexport const x = 1;\n",
    );
    assert_eq!(
        stale_in_b(&hidden),
        Vec::new(),
        "the stale-suppression comment must hide the stale marker below it"
    );
    assert_eq!(
        hidden.suppression_count,
        plain.suppression_count + 1,
        "the stale-suppression comment counts as a used suppression"
    );

    let file_level = analyze_marked_project(
        "// fallow-ignore-file stale-suppression\n// fallow-ignore-next-line unused-export\nexport const x = 1;\n",
    );
    assert_eq!(
        stale_in_b(&file_level),
        Vec::new(),
        "a file-level stale-suppression comment must hide the stale markers of the file"
    );
}

/// Issue #5580: a `stale-suppression` comment that hides no finding is not
/// stale. A stale finding for it would offer one more `stale-suppression`
/// comment, without end.
#[test]
fn unused_stale_suppression_comment_is_not_stale() {
    let results = analyze_marked_project(
        "// fallow-ignore-next-line stale-suppression\nexport const x = 1;\n// fallow-ignore-next-line stale-suppression\n// fallow-ignore-next-line stale-suppression\nexport const y = 2;\n",
    );
    assert_eq!(stale_in_b(&results), Vec::new());
}

/// Issue #5580: a marker with no kind does not hide a stale marker. Only an
/// explicit `stale-suppression` comment does, so the blanket marker stays
/// stale and no chain of markers can hide each other.
#[test]
fn blanket_marker_does_not_hide_a_stale_marker() {
    let results = analyze_marked_project(
        "// fallow-ignore-next-line\n// fallow-ignore-next-line unused-export\nexport const x = 1;\n",
    );
    assert_eq!(
        stale_in_b(&results),
        vec![(1, None), (2, Some("unused-export".to_string()))]
    );
}

/// Issue #5580: the stale finding of an `@expected-unused` tag is on the
/// export line. The `suppress-line` action puts its comment above that line,
/// and the comment hides the finding there.
#[test]
fn stale_suppression_comment_hides_a_stale_expected_unused_tag() {
    let plain = analyze_marked_project("/** @expected-unused */\nexport const x = 1;\n");
    assert_eq!(stale_in_b(&plain), vec![(2, None)]);

    let hidden = analyze_marked_project(
        "/** @expected-unused */\n// fallow-ignore-next-line stale-suppression\nexport const x = 1;\n",
    );
    assert_eq!(stale_in_b(&hidden), Vec::new());
}

/// Issue #5580: a `stale-suppression` comment does not hide a missing-reason
/// finding. The fix of that finding is a reason, not a comment.
#[test]
fn stale_suppression_comment_keeps_a_missing_reason_finding() {
    let results = analyze_marked_project_with(
        "// fallow-ignore-next-line stale-suppression -- kept\n// fallow-ignore-next-line unused-export\nexport const x = 1;\n",
        |root| {
            create_config_with_rules(root, |rules| {
                rules.require_suppression_reason = Severity::Warn;
            })
        },
    );
    let missing: Vec<u32> = results
        .stale_suppressions
        .iter()
        .filter(|s| s.path.ends_with("b.ts") && s.missing_reason)
        .map(|s| s.line)
        .collect();
    assert_eq!(missing, vec![2], "{:?}", results.stale_suppressions);
    assert!(
        !results
            .stale_suppressions
            .iter()
            .any(|s| s.path.ends_with("b.ts") && !s.missing_reason),
        "the stale finding must stay hidden: {:?}",
        results.stale_suppressions
    );
}
