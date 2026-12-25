use std::collections::BTreeSet;

use fallow_types::finding_meta::counted_result_finding_metas;

use super::{
    DEAD_CODE_CATEGORIES, LinkContext, display_summary_path, render_audit_summary,
    render_check_summary, render_combined_summary, render_duplication_summary,
    render_health_summary,
};

/// One listed complexity finding.
fn complexity_finding(name: &str) -> serde_json::Value {
    serde_json::json!({
        "path": "src/a.ts", "name": name, "line": 1, "col": 0,
        "cyclomatic": 25, "cognitive": 30, "line_count": 40,
        "exceeded": "both", "severity": "high"
    })
}

/// A health summary with a loaded baseline: `above` functions exceed a
/// threshold before the baseline, and `remaining` after it.
fn health_with_baseline(above: u64, remaining: u64) -> serde_json::Value {
    let findings: Vec<serde_json::Value> = (0..remaining)
        .map(|index| complexity_finding(&format!("f{index}")))
        .collect();
    serde_json::json!({
        "elapsed_ms": 1,
        "findings": findings,
        "vital_signs": { "avg_cyclomatic": 2.0 },
        "summary": {
            "files_analyzed": 3,
            "functions_analyzed": 90,
            "functions_above_threshold": above,
            "max_cyclomatic_threshold": 20,
            "max_cognitive_threshold": 15,
            "max_crap_threshold": 30.0,
            "baseline_staleness": {
                "baseline_entries": above,
                "matched_entries": above,
                "stale_entries": 0,
                "current_findings": above,
                "remaining_findings": remaining,
                "stale": false
            }
        }
    })
}

fn no_links() -> LinkContext {
    LinkContext {
        prefix: String::new(),
        repo: String::new(),
        sha: String::new(),
    }
}

/// A skipped dead-code pass reports 0 findings, which must not read as a
/// clean row.
#[test]
fn audit_summary_marks_skipped_sub_analyses() {
    let audit = |dead_code: bool, complexity: bool, duplication: bool| {
        serde_json::json!({
            "command": "audit",
            "verdict": "warn",
            "changed_files_count": 1,
            "elapsed_ms": 3,
            "summary": {
                "dead_code_findings": 0,
                "dead_code_skipped": dead_code,
                "complexity_skipped": complexity,
                "duplication_skipped": duplication,
                "complexity_findings": 1,
                "duplication_clone_groups": 0
            },
            "attribution": {
                "gate": "new-only",
                "dead_code_introduced": 0,
                "dead_code_inherited": 0,
                "complexity_introduced": 1,
                "complexity_inherited": 0,
                "duplication_introduced": 0,
                "duplication_inherited": 0,
                "styling_introduced": 0,
                "styling_inherited": 0
            }
        })
    };
    let out = render_audit_summary(&audit(true, false, false));
    assert!(out.contains("| Dead code | skipped | - | - |"), "{out}");
    assert!(out.contains("| Complexity | 1 | 1 | 0 |"), "{out}");
    assert!(out.contains("| Styling | 0 | 0 | 0 |"), "{out}");
    let out = render_audit_summary(&audit(false, true, true));
    assert!(out.contains("| Dead code | 0 | 0 | 0 |"), "{out}");
    assert!(out.contains("| Complexity | skipped | - | - |"), "{out}");
    assert!(out.contains("| Duplication | skipped | - | - |"), "{out}");
    assert!(out.contains("| Styling | skipped | - | - |"), "{out}");
}

#[test]
fn audit_summary_points_a_clone_row_at_the_added_copy() {
    let env = serde_json::json!({
        "command": "audit",
        "verdict": "fail",
        "changed_files_count": 1,
        "elapsed_ms": 3,
        "summary": {"dead_code_findings": 0, "complexity_findings": 0, "duplication_clone_groups": 1},
        "attribution": {"gate": "new-only", "duplication_introduced": 1, "duplication_inherited": 0},
        "duplication": {"clone_groups": [{
            "line_count": 9,
            "token_count": 80,
            "introduced": true,
            "instances": [
                {"file": "src/a.ts", "start_line": 1, "added": false},
                {"file": "src/b.ts", "start_line": 3, "added": true}
            ]
        }]}
    });
    let out = render_audit_summary(&env);
    assert!(out.contains("`src/b.ts:3`"), "{out}");
    assert!(!out.contains("`src/a.ts:1`"), "{out}");
}

#[test]
fn audit_summary_names_worsened_findings_and_their_mode() {
    let audit = |mode: &str, verdict: &str| {
        serde_json::json!({
            "command": "audit",
            "verdict": verdict,
            "changed_files_count": 1,
            "elapsed_ms": 3,
            "summary": {"dead_code_findings": 0, "complexity_findings": 1, "duplication_clone_groups": 0},
            "attribution": {
                "gate": "new-only",
                "worsened": mode,
                "dead_code_introduced": 0,
                "dead_code_inherited": 0,
                "complexity_introduced": 0,
                "complexity_inherited": 1,
                "complexity_worsened": 1,
                "duplication_introduced": 0,
                "duplication_inherited": 0
            },
            "complexity": {"findings": [{
                "path": "src/a.ts",
                "line": 1,
                "name": "run",
                "introduced": false,
                "attribution": "worsened",
                "effective_severity": "error",
                "cyclomatic": 30,
                "cognitive": 20
            }]}
        })
    };
    let out = render_audit_summary(&audit("error", "fail"));
    assert!(out.contains("| `run` | worsened |"), "{out}");
    assert!(
            out.contains("> 1 inherited complexity finding got worse than the base (status `worsened`): `--worsened error` counts them like introduced findings."),
            "{out}"
        );
    assert!(
        out.contains("*Audit gate: new-only, worsened: error."),
        "{out}"
    );
    assert!(
        !out.contains("Inherited findings are reported but"),
        "{out}"
    );

    let out = render_audit_summary(&audit("warn", "warn"));
    assert!(out.contains("| `run` | worsened |"), "{out}");
    assert!(
        out.contains("they make the verdict at least warn and do not fail it."),
        "{out}"
    );
    assert!(
        out.contains(
            "*Audit gate: new-only. Inherited findings are reported but do not fail the verdict.*"
        ),
        "{out}"
    );
}

/// With a baseline, the headline counts the functions after the
/// baseline and gives the accepted functions as context.
#[test]
fn health_summary_headline_counts_after_the_baseline() {
    let out = render_health_summary(&health_with_baseline(76, 0));
    assert!(
        out.contains("**No new functions exceed complexity thresholds (76 in the baseline)**"),
        "{out}"
    );
    let out = render_health_summary(&health_with_baseline(76, 2));
    assert!(
        out.contains("**2 new functions exceed thresholds (74 in the baseline)**"),
        "{out}"
    );
    assert!(!out.contains("76 functions"), "{out}");
}

/// The bare-run summary counts health findings after the baseline too.
#[test]
fn combined_summary_counts_health_after_the_baseline() {
    let combined = |health: serde_json::Value| {
        serde_json::json!({
            "check": { "total_findings": 0 },
            "duplication": { "clone_groups": [], "stats": {} },
            "health": health
        })
    };
    let out = render_combined_summary(&combined(health_with_baseline(76, 0)), &no_links());
    assert!(
        out.contains("no new complex functions (76 in the baseline)."),
        "{out}"
    );
    assert!(!out.contains("above threshold"), "{out}");

    let out = render_combined_summary(&combined(health_with_baseline(76, 2)), &no_links());
    assert!(out.contains("2 health findings."), "{out}");
    assert!(
        out.contains("(2 new functions above threshold, 74 in the baseline)"),
        "{out}"
    );
}

/// Without `remaining_findings` the combined count stays the summary count.
#[test]
fn combined_summary_without_a_baseline_keeps_the_summary_count() {
    let mut health = health_with_baseline(3, 3);
    health["summary"]
        .as_object_mut()
        .expect("summary")
        .remove("baseline_staleness");
    let env = serde_json::json!({
        "check": { "total_findings": 0 },
        "duplication": { "clone_groups": [], "stats": {} },
        "health": health
    });
    let out = render_combined_summary(&env, &no_links());
    assert!(out.contains("3 health findings."), "{out}");
    assert!(out.contains("(3 functions above threshold)"), "{out}");
    assert!(!out.contains("baseline"), "{out}");
}

/// A run without a finding list (for example `--score`) still counts the
/// functions above a threshold. The summary must give that count.
#[test]
fn health_summary_counts_unlisted_functions() {
    let envelope = |above: u64| {
        serde_json::json!({
            "elapsed_ms": 1,
            "summary": {
                "functions_analyzed": 5,
                "functions_above_threshold": above,
                "max_cyclomatic_threshold": 20,
                "max_cognitive_threshold": 15,
                "max_crap_threshold": 30.0
            }
        })
    };
    let out = render_health_summary(&envelope(1));
    assert!(out.contains("**1 function exceeds thresholds**"), "{out}");
    assert!(out.contains("`fallow health --complexity`"), "{out}");
    assert!(!out.contains("baseline"), "{out}");
    assert!(!out.contains("No functions exceed"), "{out}");
    let out = render_health_summary(&envelope(0));
    assert!(
        out.contains("**No functions exceed complexity thresholds**"),
        "{out}"
    );
}

/// A baselined envelope. A score-only run omits `vital_signs`; a run that
/// lists findings carries it.
fn baselined_envelope(lists_findings: bool) -> serde_json::Value {
    let mut envelope = serde_json::json!({
        "elapsed_ms": 1,
        "findings": [],
        "summary": {
            "functions_analyzed": 5,
            "functions_above_threshold": 1,
            "max_cyclomatic_threshold": 20,
            "max_cognitive_threshold": 15,
            "max_crap_threshold": 30.0,
            "baseline_staleness": {
                "baseline_entries": 2,
                "matched_entries": 2,
                "stale_entries": 0,
                "current_findings": 1,
                "stale": false
            }
        }
    });
    if lists_findings {
        envelope["vital_signs"] = serde_json::json!({ "avg_cyclomatic": 2.0 });
    }
    envelope
}

/// A run that lists findings and has a baseline that accepts every
/// finding is clean. The summary must not give the count or ask for a
/// rerun.
#[test]
fn health_summary_keeps_a_baselined_listed_run_clean() {
    let out = render_health_summary(&baselined_envelope(true));
    assert!(
        out.contains("**No functions exceed complexity thresholds**"),
        "{out}"
    );
    assert!(!out.contains("--complexity"), "{out}");
}

/// A score-only run does not list findings, so a baseline does not make
/// it clean. The count comes before the baseline, and the summary says so.
#[test]
fn health_summary_counts_unlisted_functions_on_a_baselined_score_run() {
    let out = render_health_summary(&baselined_envelope(false));
    assert!(out.contains("**1 function exceeds thresholds**"), "{out}");
    assert!(
        out.contains("The count includes the functions that the baseline accepts."),
        "{out}"
    );
    assert!(
        out.contains("Run `fallow health --complexity` with the same `--baseline`"),
        "{out}"
    );
    assert!(!out.contains("No functions exceed"), "{out}");
}

/// A run with `sections` that does not name `complexity` does not list
/// findings, also when it has `vital_signs` and a baseline. The summary
/// gives the count and the number of new functions.
#[test]
fn health_summary_reads_the_sections_member() {
    let mut env = baselined_envelope(true);
    env["sections"] = serde_json::json!(["vital-signs", "hotspots"]);
    env["summary"]["functions_above_threshold"] = serde_json::json!(3);
    env["summary"]["baseline_staleness"]["remaining_findings"] = serde_json::json!(1);
    let out = render_health_summary(&env);
    assert!(out.contains("**3 functions exceed thresholds**"), "{out}");
    assert!(out.contains("The baseline accepts 2. 1 is new."), "{out}");
    assert!(
        out.contains("Run `fallow health --complexity` with the same `--baseline`"),
        "{out}"
    );
    assert!(!out.contains("No functions exceed"), "{out}");
    assert!(!out.contains("The count includes"), "{out}");

    // A run that lists the section and no finding, with a function that the
    // baseline does not accept: `--top 0` cut the list.
    env["sections"] = serde_json::json!(["complexity", "vital-signs", "hotspots"]);
    let out = render_health_summary(&env);
    assert!(out.contains("**3 functions exceed thresholds**"), "{out}");

    env["summary"]["baseline_staleness"]["remaining_findings"] = serde_json::json!(0);
    let out = render_health_summary(&env);
    assert!(
        out.contains("**No new functions exceed complexity thresholds (3 in the baseline)**"),
        "{out}"
    );
}

/// When the baseline accepts every function, the note says so and does
/// not ask for a rerun.
#[test]
fn health_summary_with_no_new_function_does_not_ask_for_a_rerun() {
    let mut env = baselined_envelope(false);
    env["sections"] = serde_json::json!(["score"]);
    env["summary"]["baseline_staleness"]["remaining_findings"] = serde_json::json!(0);
    let out = render_health_summary(&env);
    assert!(out.contains("**1 function exceeds thresholds**"), "{out}");
    assert!(out.contains("The baseline accepts 1. 0 are new."), "{out}");
    assert!(!out.contains("--complexity"), "{out}");
}

/// Every counted dead-code kind needs a summary row with the registry
/// label and finding code, and every summary row needs a registry kind.
#[test]
fn dead_code_categories_match_counted_result_metadata() {
    let native: BTreeSet<(&str, &str, &str)> = DEAD_CODE_CATEGORIES.iter().copied().collect();
    assert_eq!(
        native.len(),
        DEAD_CODE_CATEGORIES.len(),
        "DEAD_CODE_CATEGORIES has a duplicate row"
    );
    let registry: BTreeSet<(&str, &str, &str)> = counted_result_finding_metas()
        .map(|meta| (meta.summary_label, meta.result_key, meta.code))
        .collect();
    let missing: Vec<_> = registry.difference(&native).collect();
    let extra: Vec<_> = native.difference(&registry).collect();
    assert!(
        missing.is_empty() && extra.is_empty(),
        "DEAD_CODE_CATEGORIES must match the counted result metadata \
             (label, result key, finding code).\nMissing rows: {missing:?}\nRows not in the registry: {extra:?}"
    );
}

/// Rows without a path or line tie on the first two keys. The serialized
/// row breaks the tie, so the rendered order does not depend on the input
/// order. The rows past the rendered limit are counted, not listed.
#[test]
fn pathless_rows_render_in_one_order_for_any_input_order() {
    let envelope = |names: &[String]| {
        serde_json::json!({
            "total_findings": names.len(),
            "elapsed_ms": 1,
            "unlisted_dependencies": names
                .iter()
                .map(|name| serde_json::json!({ "package_name": name, "imported_from": [] }))
                .collect::<Vec<_>>(),
        })
    };
    let names: Vec<String> = (0..40).map(|index| format!("pkg-{index:02}")).collect();
    let mut reversed = names.clone();
    reversed.reverse();
    let ordered = super::render_check_summary(&envelope(&names));
    assert_eq!(super::render_check_summary(&envelope(&reversed)), ordered);
    let first = ordered.find("pkg-00").expect("first row");
    let second = ordered.find("pkg-01").expect("second row");
    assert!(
        first < second,
        "rows follow the serialized order: {ordered}"
    );
    assert!(
        !ordered.contains("pkg-39"),
        "rows past the limit are counted only"
    );
    assert!(
        ordered.contains("15 more"),
        "the tail counts the rest: {ordered}"
    );
}

/// A saved `--group-by` envelope lists rows group by group. The summary
/// renders them in one order whatever the input order is.
#[test]
fn dead_code_rows_render_in_one_order_for_any_input_order() {
    let envelope = |paths: [&str; 3]| {
        serde_json::json!({
            "total_findings": 3,
            "elapsed_ms": 1,
            "unused_files": paths.map(|path| serde_json::json!({ "path": path })),
        })
    };
    let flat = super::render_check_summary(&envelope(["src/a.ts", "src/b.ts", "src/c.ts"]));
    let grouped = super::render_check_summary(&envelope(["src/a.ts", "src/c.ts", "src/b.ts"]));
    assert_eq!(grouped, flat);
    let a = flat.find("`src/a.ts`").expect("a");
    let b = flat.find("`src/b.ts`").expect("b");
    let c = flat.find("`src/c.ts`").expect("c");
    assert!(a < b && b < c, "rows follow path order: {flat}");
}

/// A positive-only capture has null tracked and unhit totals. The footer
/// must not print them as 0 tracked and 0 unhit.
#[test]
fn health_summary_footer_withholds_totals_for_a_partial_capture() {
    let env = serde_json::json!({
        "elapsed_ms": 1,
        "findings": [],
        "summary": { "files_analyzed": 1, "functions_analyzed": 2 },
        "runtime_coverage": {
            "findings": [{
                "path": "src/a.ts", "function": "a", "line": 1,
                "verdict": "coverage_unavailable", "invocations": null,
                "confidence": "none"
            }],
            "summary": {
                "functions_tracked": null,
                "functions_hit": 3,
                "functions_unhit": null,
                "functions_untracked": 5,
                "coverage_percent": null,
                "capture_policy": "positive_only"
            }
        }
    });
    let out = render_health_summary(&env);
    assert!(
        out.contains(
            "Partial capture: **3** functions with positive execution evidence, **5** untracked"
        ),
        "{out}"
    );
    assert!(!out.contains("tracked functions"), "{out}");
    assert!(!out.contains("unhit"), "{out}");
}

/// The summary verdict is the verdict of the sticky comment: an unenforced
/// gate of another kind leaves it at "Review needed", and a failed findings
/// gate means an error finding.
#[test]
fn combined_summary_verdict_follows_the_comment() {
    let env = |gates: serde_json::Value| {
        serde_json::json!({
            "check": { "total_findings": 0 },
            "duplication": { "clone_groups": [], "stats": {} },
            "health": health_with_baseline(3, 3),
            "gate_outcomes": gates
        })
    };
    let stale = render_combined_summary(
        &env(serde_json::json!({ "stale-baseline": { "status": "fail", "enforced": false } })),
        &no_links(),
    );
    assert!(stale.contains("**Review needed**"), "{stale}");
    let findings = render_combined_summary(
        &env(serde_json::json!({ "health-findings": { "status": "fail", "enforced": false } })),
        &no_links(),
    );
    assert!(findings.contains("**Quality gate failed**"), "{findings}");
    let enforced = render_combined_summary(
        &env(serde_json::json!({ "stale-baseline": { "status": "fail", "enforced": true } })),
        &no_links(),
    );
    assert!(enforced.contains("**Quality gate failed**"), "{enforced}");
}

/// One function breaching multiple complexity rules produces one finding row
/// per rule. The combined summary must count the actual health findings, not
/// `functions_above_threshold`, and show both totals in the complexity header.
#[test]
fn combined_summary_counts_split_multi_rule_complexity_findings() {
    let env = serde_json::json!({
        "check": { "total_findings": 0 },
        "duplication": { "clone_groups": [], "stats": {} },
        "health": {
            "elapsed_ms": 1,
            "summary": {
                "files_analyzed": 1,
                "functions_analyzed": 1,
                "functions_above_threshold": 1,
                "max_cyclomatic_threshold": 20,
                "max_cognitive_threshold": 15,
                "max_crap_threshold": 30.0
            },
            "findings": [
                {
                    "path": "src/a.ts", "name": "heavy", "line": 1, "col": 0,
                    "cyclomatic": 25, "cognitive": 30, "crap": 650.0, "line_count": 40,
                    "exceeded": "cyclomatic", "severity": "high"
                },
                {
                    "path": "src/a.ts", "name": "heavy", "line": 1, "col": 0,
                    "cyclomatic": 25, "cognitive": 30, "crap": 650.0, "line_count": 40,
                    "exceeded": "cognitive", "severity": "high"
                },
                {
                    "path": "src/a.ts", "name": "heavy", "line": 1, "col": 0,
                    "cyclomatic": 25, "cognitive": 30, "crap": 650.0, "line_count": 40,
                    "exceeded": "crap", "severity": "critical"
                }
            ]
        }
    });
    let out = render_combined_summary(&env, &no_links());
    assert!(out.contains("3 health findings."), "{out}");
    assert!(
        out.contains("(3 findings across 1 function above threshold)"),
        "{out}"
    );
    assert_eq!(out.matches("| `heavy` |").count(), 1, "{out}");
    assert!(out.contains("| **25** | **30** | **650** | 40 |"), "{out}");
}

/// Multi-rule complexity findings with a loaded baseline count the actual
/// remaining findings while keeping the baseline function counts accurate.
#[test]
fn combined_summary_counts_baselined_multi_rule_complexity_findings() {
    let mut health = health_with_baseline(76, 2);
    health["findings"] = serde_json::json!([
        {
            "path": "src/a.ts", "name": "f0", "line": 1, "col": 0,
            "cyclomatic": 25, "cognitive": 30, "line_count": 40,
            "exceeded": "cyclomatic", "severity": "high"
        },
        {
            "path": "src/a.ts", "name": "f0", "line": 1, "col": 0,
            "cyclomatic": 25, "cognitive": 30, "line_count": 40,
            "exceeded": "cognitive", "severity": "high"
        },
        {
            "path": "src/b.ts", "name": "f1", "line": 10, "col": 0,
            "cyclomatic": 22, "cognitive": 10, "line_count": 30,
            "exceeded": "cyclomatic", "severity": "moderate"
        }
    ]);
    let env = serde_json::json!({
        "check": { "total_findings": 0 },
        "duplication": { "clone_groups": [], "stats": {} },
        "health": health
    });
    let out = render_combined_summary(&env, &no_links());
    assert!(out.contains("3 health findings."), "{out}");
    assert!(
        out.contains("(3 new findings across 2 functions above threshold, 74 in the baseline)"),
        "{out}"
    );
}

/// Truncated (`--top`) and unlisted (`--score`) combined health sections keep
/// the full function count when fewer finding rows are listed, and unlisted
/// sections omit an empty table header.
#[test]
fn combined_summary_handles_truncated_and_unlisted_complexity_findings() {
    let truncated = serde_json::json!({
        "check": { "total_findings": 0 },
        "duplication": { "clone_groups": [], "stats": {} },
        "health": {
            "summary": {
                "files_analyzed": 10,
                "functions_analyzed": 80,
                "functions_above_threshold": 5,
                "max_cyclomatic_threshold": 20,
                "max_cognitive_threshold": 15
            },
            "findings": [complexity_finding("topOnly")]
        }
    });
    let out = render_combined_summary(&truncated, &no_links());
    assert!(out.contains("5 functions above threshold."), "{out}");
    assert!(!out.contains("5 health findings"), "{out}");
    assert!(out.contains("(5 functions above threshold)"), "{out}");

    let unlisted = serde_json::json!({
        "check": { "total_findings": 0 },
        "duplication": { "clone_groups": [], "stats": {} },
        "health": {
            "summary": {
                "files_analyzed": 10,
                "functions_analyzed": 80,
                "functions_above_threshold": 4,
                "max_cyclomatic_threshold": 20,
                "max_cognitive_threshold": 15
            }
        }
    });
    let out = render_combined_summary(&unlisted, &no_links());
    assert!(out.contains("4 functions above threshold."), "{out}");
    assert!(!out.contains("4 health findings"), "{out}");
    assert!(out.contains("(4 functions above threshold)"), "{out}");
    assert!(!out.contains("| File | Function |"), "{out}");
}

/// Broader health categories (threshold overrides, styling findings,
/// prop-drilling chains, and static coverage gaps) count in the combined
/// health total and avoid a false zero-findings summary.
#[test]
fn combined_summary_counts_broader_health_categories() {
    let env = serde_json::json!({
        "check": { "total_findings": 0 },
        "duplication": { "clone_groups": [], "stats": {} },
        "health": {
            "summary": {
                "files_analyzed": 3,
                "functions_analyzed": 12,
                "functions_above_threshold": 0
            },
            "findings": [],
            "threshold_findings": [{ "path": "src/a.ts", "line": 1, "problem": "bad" }],
            "styling_findings": [
                { "path": "src/a.css", "line": 2, "code": "css-specificity" },
                { "path": "src/b.css", "line": 3, "code": "css-important" }
            ],
            "prop_drilling_chains": [{ "prop": "user", "depth": 3, "hops": [] }],
            "coverage_gaps": {
                "files": [{ "path": "src/untested.ts" }],
                "exports": [{ "path": "src/untested.ts", "name": "fn" }]
            }
        }
    });
    let out = render_combined_summary(&env, &no_links());
    assert!(!out.contains("Quality gate passed"), "{out}");
    assert!(out.contains("6 health findings."), "{out}");
    assert!(out.contains("Health categories</a> (6)"), "{out}");
    assert!(out.contains("| Invalid threshold overrides | 1 |"), "{out}");
    assert!(out.contains("| Styling findings | 2 |"), "{out}");
    assert!(out.contains("| Prop drilling | 1 |"), "{out}");
    assert!(out.contains("| Untested files | 1 |"), "{out}");
    assert!(out.contains("| Untested exports | 1 |"), "{out}");
}

/// A comment finding can fail the gate of a run that has no clone and no
/// complex function, so each summary must show it.
#[test]
fn summaries_show_the_comment_findings() {
    let duplication = serde_json::json!({
        "clone_groups": [],
        "stats": { "clone_groups": 0, "total_files": 3 },
        "range_marker_problems": [{
            "path": "src/a.ts", "line": 4, "problem": "unsupported_kind",
            "token": "unused-export", "effective_severity": "error"
        }],
        "stale_suppressions": [{
            "path": "src/b.ts", "line": 9, "col": 0, "effective_severity": "error",
            "origin": { "type": "comment", "finding_kind": "code-duplication" }
        }]
    });
    let health = serde_json::json!({
        "summary": { "functions_analyzed": 2, "functions_above_threshold": 0 },
        "findings": [],
        "threshold_findings": [{
            "path": "src/c.ts", "line": 5, "problem": "invalid_key",
            "token": "complexity", "effective_severity": "error"
        }]
    });

    let out = render_duplication_summary(&duplication);
    assert!(out.contains("Invalid suppression markers (1)"), "{out}");
    assert!(
        out.contains("| `src/a.ts:4` | range markers support only"),
        "{out}"
    );
    assert!(out.contains("(`unused-export`) |"), "{out}");
    assert!(
        out.contains("| `src/b.ts` | 9 | `code-duplication` |"),
        "{out}"
    );

    let out = render_health_summary(&health);
    assert!(out.contains("Invalid threshold overrides (1)"), "{out}");
    assert!(out.contains("| `src/c.ts:5` |"), "{out}");
    assert!(out.contains("(`complexity`) |"), "{out}");

    // `--score` counts the comment in the gate and does not list it.
    let mut score = serde_json::json!({
        "summary": { "functions_analyzed": 2, "functions_above_threshold": 0 },
        "gate_outcomes": { "health-findings": { "status": "fail" } }
    });
    let note = "failed on a finding that this summary does not list";
    let out = render_health_summary(&score);
    assert!(out.contains(note), "{out}");
    // A narrowed report keeps the gate of the original run.
    score["_meta"] = serde_json::json!({ "scope": { "kind": "changed-files" } });
    let out = render_health_summary(&score);
    assert!(!out.contains(note), "{out}");
    score["_meta"] = serde_json::json!({});
    score["gate_outcomes"]["health-findings"]["status"] = "pass".into();
    let out = render_health_summary(&score);
    assert!(!out.contains(note), "{out}");

    let out = render_combined_summary(
        &serde_json::json!({
            "check": { "total_findings": 0 },
            "duplication": duplication,
            "health": { "summary": {}, "findings": [] }
        }),
        &no_links(),
    );
    assert!(!out.contains("Quality gate passed"), "{out}");
    assert!(out.contains("2 duplication comment findings."), "{out}");
    assert!(out.contains("| Invalid suppression markers | 1 |"), "{out}");
    assert!(out.contains("| Stale suppressions | 1 |"), "{out}");
}

/// Legacy v3 combined envelopes without `sections` or `remaining_findings`
/// count listed findings, treat an empty listed baselined run as clean, and
/// report unlisted score-only counts as functions above threshold.
#[test]
fn combined_summary_preserves_legacy_envelopes() {
    let legacy_unbaselined = serde_json::json!({
        "check": { "total_findings": 0 },
        "duplication": { "clone_groups": [], "stats": {} },
        "health": {
            "summary": {
                "files_analyzed": 2,
                "functions_analyzed": 10,
                "functions_above_threshold": 1,
                "max_cyclomatic_threshold": 20,
                "max_cognitive_threshold": 15
            },
            "findings": [{
                "path": "src/legacy.ts", "name": "legacyFn", "line": 4, "col": 0,
                "cyclomatic": 24, "cognitive": 22, "line_count": 50,
                "exceeded": "all", "severity": "high"
            }]
        }
    });
    let out = render_combined_summary(&legacy_unbaselined, &no_links());
    assert!(out.contains("1 health finding."), "{out}");
    assert!(out.contains("(1 function above threshold)"), "{out}");

    let legacy_baselined_listed = serde_json::json!({
        "check": { "total_findings": 0 },
        "duplication": { "clone_groups": [], "stats": {} },
        "health": baselined_envelope(true)
    });
    let out = render_combined_summary(&legacy_baselined_listed, &no_links());
    assert!(out.contains("**Quality gate passed**"), "{out}");
    assert!(!out.contains("1 health finding"), "{out}");

    let legacy_baselined_unlisted = serde_json::json!({
        "check": { "total_findings": 0 },
        "duplication": { "clone_groups": [], "stats": {} },
        "health": baselined_envelope(false)
    });
    let out = render_combined_summary(&legacy_baselined_unlisted, &no_links());
    assert!(out.contains("1 function above threshold."), "{out}");
    assert!(!out.contains("1 health finding"), "{out}");
}

/// Prop-drilling chains present in both `check` and `health` belong to `check`
/// once in the combined summary, while health-only chains still count under
/// health.
#[test]
fn combined_summary_deduplicates_shared_prop_drilling_chains() {
    let shared = serde_json::json!({
        "finding_id": "dc1:prop-drilling:same",
        "prop": "user",
        "depth": 3,
        "hops": [{ "file": "src/Page.tsx", "line": 4, "component": "Page" }]
    });
    let health_only = serde_json::json!({
        "finding_id": "dc1:prop-drilling:health-only",
        "prop": "theme",
        "depth": 3,
        "hops": [{ "file": "src/App.tsx", "line": 8, "component": "App" }]
    });
    // Saved wire reports strip `finding_id` from restored `health` rows while
    // keeping it on `check` rows; deduplication must still match them.
    let shared_restored_health = serde_json::json!({
        "prop": "user",
        "depth": 3,
        "hops": [{ "file": "src/Page.tsx", "line": 4, "component": "Page" }]
    });
    let env = serde_json::json!({
        "check": {
            "total_findings": 1,
            "prop_drilling_chains": [&shared]
        },
        "duplication": { "clone_groups": [], "stats": {} },
        "health": {
            "summary": { "files_analyzed": 1, "functions_analyzed": 1, "functions_above_threshold": 0 },
            "findings": [],
            "prop_drilling_chains": [&shared_restored_health]
        }
    });
    let out = render_combined_summary(&env, &no_links());
    assert!(out.contains("1 code finding."), "{out}");
    assert!(!out.contains("health finding"), "{out}");
    assert!(!out.contains("Health categories"), "{out}");

    let env_mixed = serde_json::json!({
        "check": {
            "total_findings": 1,
            "prop_drilling_chains": [env["check"]["prop_drilling_chains"][0].clone()]
        },
        "duplication": { "clone_groups": [], "stats": {} },
        "health": {
            "summary": { "files_analyzed": 1, "functions_analyzed": 1, "functions_above_threshold": 0 },
            "findings": [],
            "prop_drilling_chains": [env["health"]["prop_drilling_chains"][0].clone(), health_only]
        }
    });
    let out = render_combined_summary(&env_mixed, &no_links());
    assert!(out.contains("1 code finding, 1 health finding."), "{out}");
    assert!(out.contains("| Prop drilling | 1 |"), "{out}");
}

/// A scoped report whose original run failed a quality gate must not render
/// "Quality gate passed" when zero findings remain in the changed-file scope.
#[test]
fn combined_summary_zero_scope_preserves_failed_gate_verdict() {
    let env = serde_json::json!({
        "check": { "total_findings": 0 },
        "duplication": { "clone_groups": [], "stats": {} },
        "health": {
            "summary": { "files_analyzed": 1, "functions_analyzed": 1, "functions_above_threshold": 0 },
            "findings": []
        },
        "gate_outcomes": {
            "error-severity-findings": { "status": "fail", "enforced": true }
        },
        "_meta": { "scope": { "kind": "changed-files", "file_count": 0 } }
    });
    let out = render_combined_summary(&env, &no_links());
    assert!(
        out.contains("> [!CAUTION]\n> **Quality gate failed**"),
        "{out}"
    );
    assert!(out.contains("No findings in the current scope."), "{out}");
    assert!(!out.contains("Quality gate passed"), "{out}");
}

/// File-length findings (`exceeded: "file_lines"`) are labeled as files rather
/// than functions, and singular `1 file` / `1 function` labels are used across
/// both health and combined footers.
#[test]
fn summary_distinguishes_file_lines_and_uses_singular_analyzed_labels() {
    let file_only = serde_json::json!({
        "check": { "total_findings": 0 },
        "duplication": { "clone_groups": [], "stats": {} },
        "health": {
            "summary": {
                "files_analyzed": 1,
                "functions_analyzed": 1,
                "functions_above_threshold": 1,
                "max_cyclomatic_threshold": 20,
                "max_cognitive_threshold": 15,
                "max_file_lines_threshold": 5
            },
            "findings": [{
                "path": "src/long.ts", "name": "<file>", "line": 1, "col": 0,
                "cyclomatic": 1, "cognitive": 0, "line_count": 20,
                "exceeded": "file_lines", "severity": "high"
            }]
        }
    });
    let out = render_combined_summary(&file_only, &no_links());
    assert!(out.contains("1 health finding."), "{out}");
    assert!(out.contains("(1 file above threshold)"), "{out}");
    assert!(
        out.contains("**1** file, **1** function analyzed (thresholds: cyclomatic > 20, cognitive > 15, file lines > 5)"),
        "{out}"
    );

    let health_zero = serde_json::json!({
        "elapsed_ms": 1,
        "findings": [],
        "summary": {
            "files_analyzed": 1,
            "functions_analyzed": 1,
            "functions_above_threshold": 0,
            "max_cyclomatic_threshold": 20,
            "max_cognitive_threshold": 15,
            "max_crap_threshold": 30.0
        }
    });
    let out = render_health_summary(&health_zero);
    assert!(
        out.contains("1 function analyzed (max cyclomatic:"),
        "{out}"
    );

    let health_listed = serde_json::json!({
        "elapsed_ms": 1,
        "findings": [complexity_finding("onlyFn")],
        "summary": {
            "files_analyzed": 1,
            "functions_analyzed": 1,
            "functions_above_threshold": 1,
            "max_cyclomatic_threshold": 20,
            "max_cognitive_threshold": 15,
            "max_crap_threshold": 30.0
        }
    });
    let out = render_health_summary(&health_listed);
    assert!(out.contains("**1** file, **1** function analyzed"), "{out}");

    let health_unlisted = serde_json::json!({
        "elapsed_ms": 1,
        "summary": {
            "files_analyzed": 1,
            "functions_analyzed": 1,
            "functions_above_threshold": 1,
            "max_cyclomatic_threshold": 20,
            "max_cognitive_threshold": 15,
            "max_crap_threshold": 30.0
        }
    });
    let out = render_health_summary(&health_unlisted);
    assert!(
        out.contains("1 function analyzed (max cyclomatic:"),
        "{out}"
    );
}

#[test]
fn combined_summary_preserves_distinct_monorepo_prefixes_and_guards_absolute_paths() {
    let env = serde_json::json!({
        "check": { "total_findings": 0 },
        "duplication": {
            "stats": {
                "total_files": 3,
                "files_with_clones": 3,
                "clone_groups": 1,
                "clone_instances": 3,
                "duplicated_lines": 39,
                "total_lines": 120,
                "duplication_percentage": 32.5
            },
            "clone_groups": [{
                "line_count": 13,
                "token_count": 90,
                "instances": [
                    { "file": "docs/src/pages/index.astro", "start_line": 6, "end_line": 18 },
                    { "file": "packages/a/src/pages/index.astro", "start_line": 6, "end_line": 18 },
                    { "file": "/Users/dev/private-repo/packages/b/src/pages/index.astro", "start_line": 6, "end_line": 18 }
                ]
            }]
        },
        "health": {
            "summary": {
                "files_analyzed": 3,
                "functions_analyzed": 3,
                "functions_above_threshold": 3,
                "max_cyclomatic_threshold": 20,
                "max_cognitive_threshold": 15,
                "max_crap_threshold": 30
            },
            "findings": [
                { "path": "docs/src/pages/index.astro", "line": 6, "col": 0, "name": "renderDocs", "severity": "high", "exceeded": "cyclomatic", "cyclomatic": 24, "cognitive": 10, "line_count": 40 },
                { "path": "packages/a/src/pages/index.astro", "line": 6, "col": 0, "name": "renderPkgA", "severity": "high", "exceeded": "cyclomatic", "cyclomatic": 23, "cognitive": 10, "line_count": 40 },
                { "path": "C:\\Users\\dev\\private-repo\\packages\\b\\src\\pages\\index.astro", "line": 6, "col": 0, "name": "renderPkgB", "severity": "high", "exceeded": "cyclomatic", "cyclomatic": 22, "cognitive": 10, "line_count": 40 }
            ],
            "runtime_coverage": {
                "verdict": "hot-path-touched",
                "findings": [
                    { "path": "docs/src/pages/index.astro", "line": 12, "function": "deadDocs", "verdict": "safe_to_delete", "invocations": 0, "confidence": "high" },
                    { "path": "packages/a/src/pages/index.astro", "line": 12, "function": "deadPkgA", "verdict": "safe_to_delete", "invocations": 0, "confidence": "high" }
                ],
                "hot_paths": [
                    { "path": "docs/src/pages/index.astro", "line": 20, "function": "hotDocs", "invocations": 500, "percentile": 99 },
                    { "path": "packages/a/src/pages/index.astro", "line": 20, "function": "hotPkgA", "invocations": 400, "percentile": 95 }
                ]
            }
        }
    });
    let links = LinkContext {
        prefix: String::new(),
        repo: "acme/site".to_owned(),
        sha: "abc1234".to_owned(),
    };
    let out = render_combined_summary(&env, &links);
    assert!(out.contains("`docs/src/pages/index.astro:6-18`"), "{out}");
    assert!(
        out.contains("`packages/a/src/pages/index.astro:6-18`"),
        "{out}"
    );
    assert!(out.contains("`docs/src/pages/index.astro:6`"), "{out}");
    assert!(
        out.contains("`packages/a/src/pages/index.astro:6`"),
        "{out}"
    );
    assert!(out.contains("`docs/src/pages/index.astro:12`"), "{out}");
    assert!(
        out.contains("`packages/a/src/pages/index.astro:12`"),
        "{out}"
    );
    assert!(out.contains("`docs/src/pages/index.astro:20`"), "{out}");
    assert!(
        out.contains("`packages/a/src/pages/index.astro:20`"),
        "{out}"
    );
    assert!(
        !out.contains("/Users/dev") && !out.contains("private-repo"),
        "absolute filesystem prefixes must never leak: {out}"
    );
    assert!(
        !out.contains("C:\\Users") && !out.contains("Users\\dev"),
        "Windows absolute prefixes must never leak: {out}"
    );
    assert!(
        out.contains("`src/pages/index.astro:6-18`"),
        "absolute path should still trim to trailing segments: {out}"
    );
    assert!(
        out.contains("`src/pages/index.astro:6`"),
        "Windows absolute path should still trim to trailing segments: {out}"
    );
}

#[test]
fn summary_path_guard_strips_roots_unc_and_normalizes_separators() {
    assert_eq!(display_summary_path("C:/private/a.ts"), "private/a.ts");
    assert_eq!(display_summary_path(r"C:\private\a.ts"), "private/a.ts");
    assert_eq!(display_summary_path("/private/a.ts"), "private/a.ts");
    assert_eq!(display_summary_path(r"\\server\share\a.ts"), "a.ts");
    assert_eq!(display_summary_path("//server/share/sub/a.ts"), "sub/a.ts");
    assert_eq!(display_summary_path(r"\\?\UNC\server\share\a.ts"), "a.ts");
    assert_eq!(display_summary_path(r"\\?\C:\private\a.ts"), "private/a.ts");
    assert_eq!(
        display_summary_path(r"packages\a\src\pages\index.astro"),
        "packages/a/src/pages/index.astro"
    );

    let check_env = serde_json::json!({
        "total_findings": 3,
        "unused_files": [
            { "path": "C:/private/a.ts" },
            { "path": r"\\server\share\a.ts" },
            { "path": r"packages\a\src\dead.ts" }
        ],
        "unused_exports": [
            { "path": "/private/a.ts", "line": 4, "export_name": "unusedFn", "is_re_export": false }
        ]
    });
    let check_out = render_check_summary(&check_env);
    assert!(check_out.contains("`private/a.ts`"), "{check_out}");
    assert!(check_out.contains("`a.ts`"), "{check_out}");
    assert!(
        check_out.contains("`packages/a/src/dead.ts`"),
        "{check_out}"
    );
    assert!(
        !check_out.contains("C:")
            && !check_out.contains("server/share")
            && !check_out.contains("`/private/a.ts`")
            && !check_out.contains('\\'),
        "single check rows must strip roots/UNC and normalize separators:\n{check_out}"
    );

    let combined_env = serde_json::json!({
        "check": { "total_findings": 0 },
        "duplication": {
            "stats": {
                "total_files": 3, "files_with_clones": 3, "clone_groups": 1,
                "clone_instances": 3, "duplicated_lines": 10, "total_lines": 50,
                "duplication_percentage": 20.0
            },
            "clone_groups": [{
                "line_count": 5, "token_count": 40,
                "instances": [
                    { "file": "C:/private/a.ts", "start_line": 1, "end_line": 5 },
                    { "file": r"\\server\share\a.ts", "start_line": 1, "end_line": 5 },
                    { "file": r"packages\a\src\b.ts", "start_line": 1, "end_line": 5 }
                ]
            }]
        },
        "health": {
            "summary": { "files_analyzed": 1, "functions_analyzed": 1, "functions_above_threshold": 0 },
            "findings": []
        }
    });
    let links = LinkContext {
        prefix: String::new(),
        repo: "acme/site".to_owned(),
        sha: "deadbeef".to_owned(),
    };
    let combined_out = render_combined_summary(&combined_env, &links);
    assert!(
        combined_out.contains(
            "[`private/a.ts:1-5`](https://github.com/acme/site/blob/deadbeef/private/a.ts#L1-L5)"
        ),
        "{combined_out}"
    );
    assert!(
        combined_out
            .contains("[`a.ts:1-5`](https://github.com/acme/site/blob/deadbeef/a.ts#L1-L5)"),
        "{combined_out}"
    );
    assert!(
        combined_out.contains(
            "[`packages/a/src/b.ts:1-5`](https://github.com/acme/site/blob/deadbeef/packages/a/src/b.ts#L1-L5)"
        ),
        "{combined_out}"
    );
    assert!(
        !combined_out.contains("C:")
            && !combined_out.contains("server/share")
            && !combined_out.contains('\\'),
        "combined links must never leak roots, UNC authorities, or backslashes:\n{combined_out}"
    );
}

#[test]
fn report_path_prefix_applies_once_to_visible_summary_paths_and_preserves_guards() {
    use super::render_summary;
    use crate::report::github_annotations::EnvelopeKind;

    let check_env = serde_json::json!({
        "total_findings": 2,
        "unused_files": [
            { "path": "src/dead.ts" },
            { "path": "/Users/dev/private-repo/packages/b/src/secret.ts" }
        ]
    });
    let prefixed_plain = LinkContext {
        prefix: "apps/web/".to_owned(),
        repo: String::new(),
        sha: String::new(),
    };
    let check_out = render_summary(EnvelopeKind::DeadCode, &check_env, &prefixed_plain);
    assert!(check_out.contains("`apps/web/src/dead.ts`"), "{check_out}");
    assert!(
        !check_out.contains("`src/dead.ts`"),
        "project-relative label must carry prefix: {check_out}"
    );
    assert!(
        check_out.contains("`b/src/secret.ts`"),
        "absolute path guard must trim to trailing segments without prefixing: {check_out}"
    );
    assert!(
        !check_out.contains("apps/web/b/src/secret.ts") && !check_out.contains("/Users/dev"),
        "absolute path must never be prefixed or leaked: {check_out}"
    );

    let combined_env = serde_json::json!({
        "check": { "total_findings": 0 },
        "duplication": {
            "stats": {
                "total_files": 2, "files_with_clones": 2, "clone_groups": 1,
                "clone_instances": 2, "duplicated_lines": 10, "total_lines": 50,
                "duplication_percentage": 20.0
            },
            "clone_groups": [{
                "line_count": 5, "token_count": 40,
                "instances": [
                    { "file": "src/a.ts", "start_line": 1, "end_line": 5 },
                    { "file": "src/b.ts", "start_line": 1, "end_line": 5 }
                ]
            }]
        },
        "health": {
            "summary": { "files_analyzed": 1, "functions_analyzed": 1, "functions_above_threshold": 1 },
            "findings": [
                { "path": "src/complex.ts", "line": 4, "col": 0, "name": "heavy", "severity": "high", "exceeded": "cyclomatic", "cyclomatic": 24, "cognitive": 10, "line_count": 40 }
            ]
        }
    });
    let prefixed_linked = LinkContext {
        prefix: "apps/web/".to_owned(),
        repo: "acme/site".to_owned(),
        sha: "deadbeef".to_owned(),
    };
    let combined_out = render_combined_summary(&combined_env, &prefixed_linked);
    assert!(
        combined_out.contains(
            "[`apps/web/src/a.ts:1-5`](https://github.com/acme/site/blob/deadbeef/apps/web/src/a.ts#L1-L5)"
        ),
        "linked label and URL must both apply prefix once: {combined_out}"
    );
    assert!(
        !combined_out.contains("apps/web/apps/web/"),
        "link URL must never double-prefix: {combined_out}"
    );
    assert!(
        combined_out.contains("`apps/web/src/complex.ts:4`"),
        "plain table row in combined summary must apply prefix: {combined_out}"
    );

    let empty_override = LinkContext {
        prefix: String::new(),
        repo: "acme/site".to_owned(),
        sha: "deadbeef".to_owned(),
    };
    let unprefixed_out = render_combined_summary(&combined_env, &empty_override);
    assert!(
        unprefixed_out.contains(
            "[`src/a.ts:1-5`](https://github.com/acme/site/blob/deadbeef/src/a.ts#L1-L5)"
        ),
        "empty prefix override must leave paths unprefixed: {unprefixed_out}"
    );
}

#[test]
fn fix_summary_applies_report_path_prefix_to_export_and_dependency_paths() {
    use super::render_summary;
    use crate::report::github_annotations::EnvelopeKind;

    let fix_env = serde_json::json!({
        "dry_run": true,
        "total_fixed": 0,
        "fixes": [
            { "type": "remove_export", "path": "src/utils.ts", "line": 3, "name": "unusedFn" },
            { "type": "remove_dependency", "package": "left-pad", "location": "dependencies", "file": "package.json" }
        ]
    });
    let links = LinkContext {
        prefix: "apps/web/".to_owned(),
        repo: String::new(),
        sha: String::new(),
    };
    let out = render_summary(EnvelopeKind::Fix, &fix_env, &links);
    assert!(out.contains("`apps/web/src/utils.ts:3`"), "{out}");
    assert!(out.contains("`apps/web/package.json`"), "{out}");
    assert!(
        !out.contains("`src/utils.ts:3`") && !out.contains("in `package.json`"),
        "fix summary paths must include prefix: {out}"
    );
}

#[test]
fn combined_blob_links_render_plain_text_when_path_escapes_repo_root() {
    let combined_env = serde_json::json!({
        "check": { "total_findings": 0 },
        "duplication": {
            "stats": {
                "total_files": 3, "files_with_clones": 3, "clone_groups": 1,
                "clone_instances": 3, "duplicated_lines": 15, "total_lines": 50,
                "duplication_percentage": 30.0
            },
            "clone_groups": [{
                "line_count": 5, "token_count": 40,
                "instances": [
                    { "file": "../shared/util.ts", "start_line": 1, "end_line": 5 },
                    { "file": "../../../outside.ts", "start_line": 2, "end_line": 6 },
                    { "file": "src/../../escape.ts", "start_line": 3, "end_line": 7 }
                ]
            }]
        },
        "health": {
            "summary": { "files_analyzed": 1, "functions_analyzed": 1, "functions_above_threshold": 0 },
            "findings": []
        }
    });

    let prefixed_links = LinkContext {
        prefix: "packages/app/".to_owned(),
        repo: "acme/monorepo".to_owned(),
        sha: "deadbeef".to_owned(),
    };
    let prefixed_out = render_combined_summary(&combined_env, &prefixed_links);
    assert!(
        prefixed_out.contains(
            "[`packages/shared/util.ts:1-5`](https://github.com/acme/monorepo/blob/deadbeef/packages/shared/util.ts#L1-L5)"
        ),
        "in-repo relative traversal absorbed by prefix stays linked: {prefixed_out}"
    );
    assert!(
        prefixed_out.contains("`packages/app/../../../outside.ts:2-6`")
            && !prefixed_out.contains(
                "](https://github.com/acme/monorepo/blob/deadbeef/packages/app/../../../outside.ts"
            ),
        "repo-escaping path must render as plain text instead of a blob URL: {prefixed_out}"
    );

    let root_links = LinkContext {
        prefix: String::new(),
        repo: "acme/monorepo".to_owned(),
        sha: "deadbeef".to_owned(),
    };
    let root_out = render_combined_summary(&combined_env, &root_links);
    assert!(
        root_out.contains("`../shared/util.ts:1-5`")
            && !root_out
                .contains("](https://github.com/acme/monorepo/blob/deadbeef/../shared/util.ts"),
        "leading .. without prefix escapes repo root and must render plain text: {root_out}"
    );
    assert!(
        root_out.contains("`src/../../escape.ts:3-7`")
            && !root_out
                .contains("](https://github.com/acme/monorepo/blob/deadbeef/src/../../escape.ts"),
        "nested .. that climbs above repo root must render plain text: {root_out}"
    );
}

/// An inherited or a worsened finding must not hide the new finding of the same
/// function.
#[test]
fn audit_complexity_row_shows_the_new_finding_of_a_function() {
    let finding = |exceeded: &str, severity: &str, introduced: bool| {
        serde_json::json!({
            "path": "src/a.ts", "name": "heavy", "line": 1, "col": 0,
            "cyclomatic": 25, "cognitive": 30, "crap": 12.0, "line_count": 40,
            "exceeded": exceeded, "severity": "high", "coverage_tier": "none",
            "effective_severity": severity, "introduced": introduced
        })
    };
    let env = serde_json::json!({
        "attribution": { "gate": "new-only" },
        "complexity": { "findings": [
            finding("cyclomatic", "error", false),
            finding("cognitive", "warn", true)
        ] }
    });
    let mut worsened = finding("cyclomatic", "error", false);
    worsened["attribution"] = "worsened".into();
    let gated = serde_json::json!({
        "attribution": { "gate": "new-only", "worsened": "error" },
        "complexity": { "findings": [worsened, finding("cognitive", "error", true)] }
    });
    for (env, severity) in [(env, "warn"), (gated, "error")] {
        let out = super::github_summary_audit_rows::audit_complexity_section(&env);
        assert_eq!(out.matches("| `heavy` |").count(), 1, "{out}");
        let row = format!("| `heavy` | new | {severity} | high | **25** | **30** | none | 12 |");
        assert!(out.contains(&row), "{out}");
    }
}

#[test]
fn audit_complexity_row_keeps_the_growth_of_a_new_finding() {
    let finding = |name: &str, line: u64, exceeded: &str, introduced: bool| {
        serde_json::json!({
            "path": "src/a.ts", "name": name, "line": line, "col": 0,
            "cyclomatic": 25, "cognitive": 30, "crap": 12.0, "line_count": 40,
            "exceeded": exceeded, "severity": "high", "coverage_tier": "none",
            "effective_severity": "error", "introduced": introduced
        })
    };
    let mut worsened = finding("grown", 1, "cyclomatic", false);
    worsened["attribution"] = "worsened".into();
    worsened["worsened_metrics"] =
        serde_json::json!([{ "metric": "cyclomatic", "base": 20, "head": 25 }]);
    worsened["anchor"] = serde_json::json!({ "cyclomatic": 20, "cognitive": 28, "lines": 38 });
    worsened["tolerance"] = serde_json::json!({ "cyclomatic": 2, "cognitive": 3, "lines": 5 });
    worsened["anchor_source"] = "base".into();

    let fresh = finding("fresh", 10, "cognitive", true);
    let env = serde_json::json!({
        "attribution": { "gate": "new-only", "worsened": "error" },
        "complexity": { "findings": [
            worsened,
            finding("grown", 1, "cognitive", true),
            fresh
        ] }
    });
    let out = super::github_summary_audit_rows::audit_complexity_section(&env);
    assert!(out.contains("Growth |"), "{out}");
    assert_eq!(out.matches("| `grown` |").count(), 1, "{out}");
    let grown_row = out
        .lines()
        .find(|line| line.contains("| `grown` |"))
        .expect("grown row");
    assert!(grown_row.contains("| new |"), "{grown_row}");
    assert!(grown_row.contains("cyclomatic 20 -> 25"), "{grown_row}");
    let fresh_row = out
        .lines()
        .find(|line| line.contains("| `fresh` |"))
        .expect("fresh row");
    assert!(!fresh_row.contains("->"), "{fresh_row}");

    let only_fresh = serde_json::json!({
        "attribution": { "gate": "new-only", "worsened": "error" },
        "complexity": { "findings": [fresh] }
    });
    let only_fresh_out = super::github_summary_audit_rows::audit_complexity_section(&only_fresh);
    assert!(!only_fresh_out.contains("Growth"), "{only_fresh_out}");
}
