use super::{compare, fixture};
use serde_json::json;

#[test]
fn dead_code() {
    compare(
        &fixture(),
        &["dead-code", "--explain"],
        "analyze",
        json!({"kind":"dead-code"}),
    );
}

#[test]
fn file_filters() {
    let run = fixture();
    std::fs::write(
        run.root.join("src/a.ts"),
        "import './index'; export const compute = () => 1;",
    )
    .unwrap();
    for kind in ["dead-code", "architecture"] {
        let all = super::cli(&run.root, &[kind]);
        let filtered = compare(
            &run,
            &[kind, "--explain", "--file", "src/tiny.ts"],
            "analyze",
            json!({"kind":kind,"files":["src/tiny.ts"]}),
        );
        assert!(
            all["findings"].as_array().unwrap().len()
                > filtered["findings"].as_array().unwrap().len()
        );
    }
    compare(
        &run,
        &["project", "info", "--files", "--entry-points", "--plugins"],
        "project",
        json!({"kind":"info","sections":["files","entry_points","plugins"]}),
    );
    compare(
        &run,
        &["project", "boundaries"],
        "project",
        json!({"kind":"info","sections":["boundaries"]}),
    );
}

#[test]
fn changed_files() {
    let run = fixture();
    compare(
        &run,
        &["dead-code", "--explain", "--changed-since", &run.base],
        "analyze",
        json!({"kind":"dead-code","changed_since":run.base}),
    );
}

#[test]
fn architecture() {
    compare(
        &fixture(),
        &["architecture", "--explain"],
        "analyze",
        json!({"kind":"architecture"}),
    );
}

#[test]
fn duplication() {
    compare(
        &fixture(),
        &["duplication", "--explain"],
        "analyze",
        json!({"kind":"duplication","include_fragments":true}),
    );
}

#[test]
fn health() {
    compare(
        &fixture(),
        &[
            "health",
            "--explain",
            "--only-rules",
            "complexity,untested-file",
        ],
        "analyze",
        json!({"kind":"health","only_rules":["complexity","untested-file"]}),
    );
}

#[test]
fn flags() {
    let run = fixture();
    std::fs::write(
        run.root.join("src/index.ts"),
        "if (process.env.FEATURE_ALPHA) { console.log('on'); }\n",
    )
    .unwrap();
    let report = compare(
        &run,
        &["flags", "--explain"],
        "analyze",
        json!({"kind":"flags"}),
    );
    assert_eq!(report["feature_flags"][0]["flag_name"], "FEATURE_ALPHA");
}

#[test]
fn combined() {
    compare(
        &fixture(),
        &["--explain"],
        "analyze",
        json!({"kind":"combined"}),
    );
}

#[test]
fn combined_omits_the_section_of_each_skipped_analysis() {
    let run = fixture();
    for (selected, key, absent) in [
        ("architecture", "architecture", ("dead-code", "dead_code")),
        ("dead-code", "dead_code", ("architecture", "architecture")),
    ] {
        let report = compare(
            &run,
            &["--explain", "--only-analyses", selected],
            "analyze",
            json!({"kind":"combined","only_analyses":[selected]}),
        );
        assert_eq!(
            report["skipped"],
            json!([
                {"analysis":absent.0,"reason":"not-requested"},
                {"analysis":"duplication","reason":"not-requested"},
                {"analysis":"health","reason":"not-requested"}
            ])
        );
        assert!(report[key].is_object(), "{report}");
        assert!(report.get(absent.1).is_none(), "{report}");
    }
}

#[test]
fn a_production_run_states_its_mode_in_each_dead_code_report() {
    let run = fixture();
    for (command, arguments, section) in [
        (&["dead-code"][..], json!({"kind":"dead-code"}), ""),
        (&["architecture"], json!({"kind":"architecture"}), ""),
        (
            &["dead-code", "--group-by", "directory"],
            json!({"kind":"dead-code","group_by":"directory"}),
            "",
        ),
        (&[], json!({"kind":"combined"}), "/dead_code"),
        (
            &["--only-analyses", "architecture"],
            json!({"kind":"combined","only_analyses":["architecture"]}),
            "/architecture",
        ),
    ] {
        let mut arguments = arguments;
        arguments["production"] = json!(true);
        let report = compare(
            &run,
            &[command, &["--explain", "--production"]].concat(),
            "analyze",
            arguments,
        );
        assert_eq!(
            report.pointer(&format!("{section}/production")),
            Some(&json!(true)),
            "{report}"
        );
    }
    let report = compare(
        &run,
        &[
            "audit",
            "--explain",
            "--base",
            &run.base,
            "--only-analyses",
            "architecture",
            "--production",
        ],
        "audit",
        json!({"base":run.base,"only_analyses":["architecture"],"production":true}),
    );
    assert_eq!(report["architecture"]["production"], true, "{report}");
}

#[test]
fn audit_verdict() {
    let run = fixture();
    compare(
        &run,
        &["audit", "--explain", "--base", &run.base],
        "audit",
        json!({"base":run.base}),
    );
}

#[test]
fn audit_omits_the_section_of_each_skipped_analysis() {
    let run = fixture();
    for (filter, argument, selected, key, absent) in [
        (
            "--only-analyses",
            "only_analyses",
            "architecture",
            "architecture",
            "dead_code",
        ),
        (
            "--skip-analyses",
            "skip_analyses",
            "architecture",
            "dead_code",
            "architecture",
        ),
    ] {
        let report = compare(
            &run,
            &["audit", "--explain", "--base", &run.base, filter, selected],
            "audit",
            json!({"base":run.base,argument:[selected]}),
        );
        assert!(
            report["skipped"].as_array().is_some_and(|rows| rows
                .contains(&json!({"analysis":absent.replace('_', "-"),"reason":"not-requested"}))),
            "{report}"
        );
        assert!(report[key].is_object(), "{report}");
        assert!(report.get(absent).is_none(), "{report}");
    }
}

#[test]
fn guard() {
    compare(
        &fixture(),
        &["guard", "src/a.ts"],
        "guard",
        json!({"files":["src/a.ts"]}),
    );
}

#[test]
fn inspect() {
    compare(
        &fixture(),
        &["inspect", "--file", "src/a.ts"],
        "inspect",
        json!({"kind":"target","target":{"type":"file","file":"src/a.ts"}}),
    );
}

#[test]
fn project_info() {
    let report = compare(
        &fixture(),
        &["project", "info"],
        "project",
        json!({"kind":"info"}),
    );
    assert_eq!(report["file_count"], 4);
}

#[test]
fn suppressions() {
    let run = fixture();
    for file in ["src/a.ts", "src/b.ts"] {
        std::fs::write(
            run.root.join(file),
            "// fallow-ignore-file unused-file\nexport const x = 1;\n",
        )
        .unwrap();
    }
    let report = compare(
        &run,
        &["project", "suppressions", "--file", "src/a.ts"],
        "project",
        json!({"kind":"suppressions","files":["src/a.ts"]}),
    );
    assert_eq!(report["files"].as_array().unwrap().len(), 1);
}

#[test]
fn project_info_production() {
    let run = fixture();
    std::fs::write(run.root.join("src/a.test.ts"), "export const test = 1;\n").unwrap();
    for (flag, production, count) in [("--production", true, 4), ("--no-production", false, 5)] {
        let report = compare(
            &run,
            &["project", "info", flag],
            "project",
            json!({"kind":"info","production":production}),
        );
        assert_eq!(report["file_count"], count);
    }
}

#[test]
fn security() {
    let run = fixture();
    for file in ["src/a.ts", "src/b.ts"] {
        std::fs::write(
            run.root.join(file),
            include_str!("../../../../../../tests/fixtures/security-dangerous-html/src/sink.ts"),
        )
        .unwrap();
    }
    let full = compare(
        &run,
        &[
            "security",
            "--candidates",
            "--gate",
            "new",
            "--changed-since",
            &run.base,
            "--skip-rules",
            "server-leaks",
            "--file",
            "src/a.ts",
        ],
        "security",
        json!({"candidates":true,"gate":"new","changed_since":run.base,"skip_rules":["server-leaks"],"files":["src/a.ts"]}),
    );
    let counts = compare(
        &run,
        &[
            "security",
            "--candidates",
            "--gate",
            "new",
            "--changed-since",
            &run.base,
            "--skip-rules",
            "server-leaks",
            "--file",
            "src/a.ts",
            "--summary",
        ],
        "security",
        json!({"candidates":true,"gate":"new","changed_since":run.base,"skip_rules":["server-leaks"],"files":["src/a.ts"],"summary":true}),
    );
    assert!(full["summary"]["total_findings"].as_u64().unwrap() > 0);
    assert_eq!(
        counts["summary"]["security_findings"],
        full["summary"]["total_findings"]
    );
    assert!(counts.get("findings").is_none());
    assert_eq!(counts["exit_code"], full["exit_code"]);
    assert_eq!(counts["gate_outcomes"], full["gate_outcomes"]);
    assert_eq!(counts["exit_code"], 8);
    assert_eq!(counts["gate_outcomes"]["security"]["status"], "fail");
    assert_eq!(counts["gate_outcomes"]["security"]["enforced"], true);
}

#[test]
fn fix_preview() {
    compare(&fixture(), &["fix", "--dry-run"], "fix_preview", json!({}));
}

#[test]
fn mutation_plan() {
    let run = fixture();
    compare(
        &run,
        &["mutation", "--plan", "--all"],
        "mutation",
        json!({"kind":"plan","all":true}),
    );
    compare(
        &run,
        &["mutation", "--plan", "src"],
        "mutation",
        json!({"kind":"plan","paths":["src"]}),
    );
}

fn saved_mutant(run: &super::Checkout) -> String {
    let plan = super::cli(&run.root, &["mutation", "--plan", "--all"]);
    let mut mutant = plan["mutants"][0].clone();
    mutant["status"] = json!("survived");
    let report = json!({"kind":"mutation","id_epoch":plan["id_epoch"],"mutants":[mutant]});
    std::fs::write(run.root.join("saved.json"), report.to_string()).unwrap();
    mutant["mutant_id"].as_str().unwrap().to_owned()
}

#[test]
fn mutation_tasks() {
    let run = fixture();
    let id = saved_mutant(&run);
    let report = compare(
        &run,
        &["mutation", "tasks", "--report", "saved.json"],
        "mutation",
        json!({"kind":"tasks","report":"saved.json"}),
    );
    assert_eq!(report["tasks"][0]["mutant_id"], id);
}

#[test]
fn mutation_inspect() {
    let run = fixture();
    let id = saved_mutant(&run);
    let report = compare(
        &run,
        &["mutation", "inspect", &id, "--report", "saved.json"],
        "mutation",
        json!({"kind":"inspect","report":"saved.json","mutant_id":id}),
    );
    assert_eq!(report["mutant_id"], id);
}

#[test]
fn trace_file() {
    compare(
        &fixture(),
        &["dead-code", "--trace-file", "src/a.ts"],
        "inspect",
        json!({"kind":"file","file":"src/a.ts"}),
    );
}

#[test]
fn trace_export() {
    compare(
        &fixture(),
        &["dead-code", "--trace", "src/a.ts:compute"],
        "inspect",
        json!({"kind":"export","file":"src/a.ts","export_name":"compute"}),
    );
}

#[test]
fn impact_closure() {
    compare(
        &fixture(),
        &["dead-code", "--impact-closure", "src/a.ts"],
        "inspect",
        json!({"kind":"impact-closure","file":"src/a.ts"}),
    );
}

#[test]
fn trace_symbol() {
    let report = compare(
        &fixture(),
        &[
            "dead-code",
            "--explain",
            "--type-aware",
            "--trace",
            "src/a.ts:compute",
        ],
        "trace",
        json!({"kind":"symbol","file":"src/a.ts","export_name":"compute"}),
    );
    assert_eq!(report["semantic"]["status"], "complete");
    assert_eq!(report["semantic"]["total_reference_count"], 1);
}

#[test]
fn symbol_impact() {
    let report = compare(
        &fixture(),
        &[
            "dead-code",
            "--explain",
            "--type-aware",
            "--symbol-impact",
            "src/a.ts:compute",
        ],
        "trace",
        json!({"kind":"symbol-impact","file":"src/a.ts","export_name":"compute"}),
    );
    assert_eq!(report["status"], "complete");
    assert_eq!(report["total_direct_consumer_count"], 1);
}

#[test]
fn inspect_symbol() {
    compare(
        &fixture(),
        &["inspect", "--symbol", "src/a.ts:compute", "--symbol-chain"],
        "inspect",
        json!({"kind":"target","target":{"type":"symbol","file":"src/a.ts","export_name":"compute"},"symbol_chain":true}),
    );
}

#[test]
fn summary_preserves_counts_and_gate_outcomes() {
    let run = fixture();
    std::fs::write(
        run.root.join("src/index.ts"),
        "import './a'; import './tiny'; if (process.env.FEATURE_ALPHA) { console.log('on'); }\n",
    )
    .unwrap();
    std::fs::write(run.root.join("src/tiny.ts"), "import './index';\n").unwrap();
    for (tool, args, mut params) in [
        ("analyze", vec![], json!({"kind":"combined"})),
        ("analyze", vec!["dead-code"], json!({"kind":"dead-code"})),
        (
            "analyze",
            vec!["architecture"],
            json!({"kind":"architecture"}),
        ),
        (
            "analyze",
            vec!["duplication"],
            json!({"kind":"duplication"}),
        ),
        ("analyze", vec!["health"], json!({"kind":"health"})),
        ("analyze", vec!["flags"], json!({"kind":"flags"})),
        (
            "audit",
            vec!["audit", "--base", &run.base],
            json!({"base":run.base}),
        ),
        (
            "audit",
            vec!["audit", "--brief", "--base", &run.base],
            json!({"kind":"brief","base":run.base}),
        ),
    ] {
        let full = super::cli(&run.root, &args);
        let count = if params["kind"] == "flags" {
            &full["total_flags"]
        } else {
            &full["summary"]["total_findings"]
        };
        assert!(count.as_u64().unwrap() > 0, "{args:?}");
        params["summary"] = json!(true);
        let report = compare(
            &run,
            &[args.as_slice(), &["--explain", "--summary"]].concat(),
            tool,
            params,
        );
        for key in [
            "kind",
            "summary",
            "total_flags",
            "attribution",
            "base_snapshot_skipped",
            "skipped",
            "entry_points",
            "cascade_hidden",
            "misplaced_dependencies_hidden",
            "baseline_deltas",
            "regression",
            "large_functions_omitted",
            "gate_outcomes",
            "exit_code",
        ] {
            assert_eq!(report[key], full[key], "{args:?}: {key}");
        }
        assert_summary_fields(&report, &full);
    }
}

fn assert_summary_fields(report: &serde_json::Value, full: &serde_json::Value) {
    for section in ["dead_code", "architecture", "duplication", "health"] {
        assert_eq!(
            report[section]["summary"], full[section]["summary"],
            "{section}"
        );
        assert_eq!(
            report[section]["stats"], full[section]["stats"],
            "{section}"
        );
        assert!(report[section].get("findings").is_none(), "{section}");
    }
    for detail in [
        "findings",
        "feature_flags",
        "file_scores",
        "targets",
        "clone_families",
        "near_clone_groups",
        "triage",
        "next_steps",
    ] {
        assert!(report.get(detail).is_none(), "{detail}");
    }
}

#[test]
fn summary_preserves_group_totals_and_health_score() {
    let run = fixture();
    for kind in ["dead-code", "architecture", "duplication", "health"] {
        let args = [kind, "--group-by", "directory"];
        let full = super::cli(&run.root, &args);
        let counts = compare(
            &run,
            &[args.as_slice(), &["--summary"]].concat(),
            "analyze",
            json!({"kind":kind,"group_by":"directory","summary":true}),
        );
        assert_summary_fields(&counts, &full);
        let groups = full["groups"].as_array().unwrap();
        let summaries = counts["groups"].as_array().unwrap();
        assert_eq!(groups.len(), summaries.len(), "{kind}");
        for (group, summary) in groups.iter().zip(summaries) {
            for key in [
                "key",
                "owners",
                "total_findings",
                "stats",
                "files_analyzed",
                "functions_above_threshold",
                "hotspot_count",
                "health_score",
                "severity_critical_count",
                "severity_high_count",
                "severity_moderate_count",
            ] {
                assert_eq!(summary[key], group[key], "{kind}: {key}");
            }
            for detail in [
                "findings",
                "file_scores",
                "targets",
                "hotspots",
                "large_functions",
                "clone_families",
            ] {
                assert!(summary.get(detail).is_none(), "{kind}: {detail}");
            }
        }
        for key in [
            "kind",
            "grouped_by",
            "summary",
            "gate_outcomes",
            "exit_code",
        ] {
            assert_eq!(counts[key], full[key], "{kind}: {key}");
        }
    }
    let full = super::cli(&run.root, &["health", "--score"]);
    let counts = compare(
        &run,
        &["health", "--score", "--summary"],
        "analyze",
        json!({"kind":"health","score":true,"summary":true}),
    );
    assert!(counts["health_score"]["score"].is_number());
    assert_eq!(counts["health_score"], full["health_score"]);
}
