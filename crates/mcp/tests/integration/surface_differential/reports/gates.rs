use std::fs;
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

use super::{cli, compare, fixture};

fn failed(report: &Value, gate: &str) {
    let outcome = &report["gate_outcomes"][gate];
    assert_eq!(outcome["status"], "fail", "{gate}: {outcome}");
    assert_eq!(outcome["enforced"], true);
    assert_eq!(report["exit_code"], 1);
}

#[test]
fn baseline() {
    let run = fixture();
    fs::write(
        run.root.join(".fallowrc.json"),
        r#"{"rules":{"unused-file":"error"}}"#,
    )
    .unwrap();
    let path = run.root.join("saved.json");
    let file = path.to_str().unwrap();
    let before = cli(&run.root, &["dead-code", "--save-baseline", file]);
    failed(&before, "error-severity-findings");
    let report = compare(
        &run,
        &["dead-code", "--explain", "--baseline", file],
        "analyze",
        json!({"kind":"dead-code","baseline":file}),
    );
    assert_eq!(report["gate_outcomes"]["stale-baseline"]["status"], "pass");
    assert_eq!(report["exit_code"], 0);
}

#[test]
fn regression() {
    let run = fixture();
    let path = run.root.join("counts.json");
    let file = path.to_str().unwrap();
    cli(
        &run.root,
        &["dead-code", "--save-regression-baseline", file],
    );
    for name in ["more", "extra"] {
        fs::write(
            run.root.join(format!("src/{name}.ts")),
            "export const x = 0;\n",
        )
        .unwrap();
    }
    let report = compare(
        &run,
        &[
            "dead-code",
            "--explain",
            "--fail-on-regression",
            "--tolerance",
            "1",
            "--regression-baseline",
            file,
        ],
        "analyze",
        json!({"kind":"dead-code","fail_on_regression":true,"tolerance":"1","regression_baseline":file}),
    );
    failed(&report, "regression");
    assert_eq!(
        report["gate_outcomes"]["regression"]["threshold_label"],
        "1"
    );
}

#[test]
fn group_by() {
    let report = compare(
        &fixture(),
        &["dead-code", "--explain", "--group-by", "directory"],
        "analyze",
        json!({"kind":"dead-code","group_by":"directory"}),
    );
    assert_eq!(report["grouped_by"], "directory");
}

#[test]
fn duplication_threshold() {
    let report = compare(
        &fixture(),
        &["duplication", "--explain", "--threshold", "0.1"],
        "analyze",
        json!({"kind":"duplication","threshold":0.1,"include_fragments":true}),
    );
    failed(&report, "duplication-threshold");
}

#[test]
fn duplication_rule_selection() {
    const CLONE: &str = "code-duplication";
    const INVALID: &str = "invalid-suppression-marker";
    const STALE: &str = "stale-suppression";
    let run = fixture();
    fs::write(
        run.root.join("src/tiny.ts"),
        "// fallow-ignore-end code-duplication\n// fallow-ignore-next-line code-duplication\nexport const tiny = 1;\n",
    )
    .unwrap();
    let config = run.root.join(".fallowrc.json");
    fs::write(
        &config,
        r#"{"rules":{"invalid-suppression-marker":"error","stale-suppression":"warn"}}"#,
    )
    .unwrap();
    let check = |action: &str, names: &[&str], expected: &[&str]| {
        let flag = format!("--{action}-rules={}", names.join(","));
        let mut params = json!({"kind":"duplication","threshold":0,"include_fragments":true});
        params[format!("{action}_rules")] = json!(names);
        let report = compare(
            &run,
            &["duplication", "--explain", "--threshold", "0", &flag],
            "analyze",
            params,
        );
        let rules: Vec<_> = report["findings"]
            .as_array()
            .unwrap()
            .iter()
            .map(|finding| finding["rule"].as_str().unwrap())
            .collect();
        assert_eq!(rules, expected, "{flag}");
        let gates = &report["gate_outcomes"];
        if expected.contains(&CLONE) {
            assert_eq!(gates["duplication-threshold"]["status"], "fail", "{flag}");
            assert_eq!(gates["duplication-findings"]["status"], "pass", "{flag}");
        } else {
            for gate in ["duplication-findings", "duplication-threshold"] {
                assert_eq!(
                    gates[gate],
                    json!({"status":"skipped","enforced":false}),
                    "{flag}"
                );
            }
        }
        assert_eq!(
            gates["error-severity-findings"]["status"] == "fail",
            expected.contains(&INVALID),
            "{flag}"
        );
        report
    };
    check("only", &[CLONE], &[CLONE]);
    check("only", &[STALE], &[STALE]);
    check("only", &[INVALID], &[INVALID]);
    check("only", &["suppressions"], &[INVALID, STALE]);
    check("skip", &["suppressions"], &[CLONE]);
    check("skip", &[CLONE], &[INVALID, STALE]);
    check("only", &[], &[]);
    check("skip", &[], &[CLONE, INVALID, STALE]);

    fs::write(
        &config,
        r#"{"rules":{"invalid-suppression-marker":"off","stale-suppression":"off"}}"#,
    )
    .unwrap();
    let off = check("only", &["suppressions", INVALID], &[]);
    let notes = off["workspace_diagnostics"].as_array().unwrap();
    assert_eq!(notes.len(), 2);
    for (rule, name) in [(STALE, "suppressions"), (INVALID, INVALID)] {
        assert!(notes.iter().any(|note| note["kind"] == "requested-rule-off"
            && note["rule"] == rule
            && note["flag"] == format!("--only-rules {name}")));
    }
    fs::write(
        &config,
        r#"{"rules":{"code-duplication":"off"},"overrides":[{"files":["src/b.ts"],"rules":{"code-duplication":"warn"}}]}"#,
    ).unwrap();
    let enabled = check("only", &[CLONE], &[CLONE]);
    assert!(
        enabled["workspace_diagnostics"]
            .as_array()
            .is_none_or(Vec::is_empty)
    );
    fs::write(config, r#"{"rules":{"code-duplication":"off"}}"#).unwrap();
    let off = check("only", &[CLONE], &[]);
    let notes = off["workspace_diagnostics"].as_array().unwrap();
    assert_eq!(notes.len(), 2);
    assert!(
        notes
            .iter()
            .any(|note| note["kind"] == "requested-rule-off" && note["rule"] == CLONE)
    );
    assert!(
        notes
            .iter()
            .any(|note| note["kind"] == "duplication-threshold-skipped")
    );
}

#[test]
fn disabled_duplication_without_a_threshold_has_only_the_findings_gate() {
    let run = fixture();
    fs::write(
        run.root.join(".fallowrc.json"),
        r#"{"rules":{"code-duplication":"off"}}"#,
    )
    .unwrap();
    let report = compare(
        &run,
        &["duplication", "--explain", "--only-rules=code-duplication"],
        "analyze",
        json!({"kind":"duplication","only_rules":["code-duplication"],"include_fragments":true}),
    );
    let gates = &report["gate_outcomes"];
    assert_eq!(
        gates["duplication-findings"],
        json!({"status":"skipped","enforced":false})
    );
    assert!(gates.get("duplication-threshold").is_none());
    assert_eq!(report["workspace_diagnostics"].as_array().unwrap().len(), 1);
}

#[test]
fn explain_skipped() {
    let run = fixture();
    let skipped = run.root.join("storybook-static");
    fs::create_dir(&skipped).unwrap();
    fs::copy(run.root.join("src/a.ts"), skipped.join("copy.ts")).unwrap();
    fs::write(
        run.root.join(".fallowrc.json"),
        r#"{"duplication":{"threshold":1}}"#,
    )
    .unwrap();
    let report = compare(
        &run,
        &["duplication", "--explain", "--explain-skipped"],
        "analyze",
        json!({"kind":"duplication","explain_skipped":true,"include_fragments":true}),
    );
    failed(&report, "duplication-threshold");
    assert_eq!(report["stats"]["clone_instances"], 2);
    assert_eq!(report["stats"]["duplication_percentage"], 100.0);
}

fn health(args: &[&str], params: Value) -> Value {
    compare(
        &fixture(),
        &[&["health", "--explain"][..], args].concat(),
        "analyze",
        {
            let mut input = params;
            input["kind"] = json!("health");
            input
        },
    )
}

#[test]
fn health_threshold_override_selection() {
    let run = fixture();
    let rule = "invalid-threshold-override";
    fs::write(
        run.root.join("src/tiny.ts"),
        "// fallow-override-threshold-next-line maxCognitive=no -- parser\nexport const tiny = 1;\n",
    )
    .unwrap();
    let set_rules = |config: Value| {
        fs::write(run.root.join(".fallowrc.json"), config.to_string()).unwrap();
    };
    set_rules(json!({"rules": {rule: "error"}}));
    let report = compare(
        &run,
        &["health", "--explain", "--only-rules", "suppressions"],
        "analyze",
        json!({"kind":"health","only_rules":["suppressions"]}),
    );
    failed(&report, "health-findings");
    assert_eq!(report["summary"]["total_findings"], 1);
    assert_eq!(report["findings"][0]["rule"], rule);
    assert_eq!(report["findings"][0]["details"]["problem"], "invalid_value");
    let score = compare(
        &run,
        &["health", "--explain", "--score", "--only-rules", rule],
        "analyze",
        json!({"kind":"health","score":true,"only_rules":[rule]}),
    );
    failed(&score, "health-findings");
    assert_eq!(score["findings"], json!([]));
    assert_eq!(
        score["gate_outcomes"]["health-findings"]["observed"],
        report["gate_outcomes"]["health-findings"]["observed"]
    );
    set_rules(json!({
        "rules": {rule: "off"},
        "overrides": [{"files": ["src/**"], "rules": {rule: "error"}}]
    }));
    let scoped = compare(
        &run,
        &["health", "--explain"],
        "analyze",
        json!({"kind":"health"}),
    );
    assert_eq!(scoped["summary"]["by_rule"][rule], 1);

    set_rules(json!({"rules": {rule: "off"}}));
    let off = compare(
        &run,
        &["health", "--explain", "--only-rules", rule],
        "analyze",
        json!({"kind":"health","only_rules":[rule]}),
    );
    assert_eq!(off["findings"], json!([]));
    assert_eq!(off["exit_code"], 0);
    assert!(
        off["workspace_diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|note| {
                note["kind"] == "requested-rule-off"
                    && note["rule"] == rule
                    && note["flag"] == format!("--only-rules {rule}")
            })
    );
}

#[test]
fn health_min_score() {
    let report = health(&["--min-score", "100"], json!({"min_score":100}));
    failed(&report, "health-min-score");
}

#[test]
fn health_min_severity() {
    let report = health(
        &["--min-severity", "critical"],
        json!({"min_severity":"critical"}),
    );
    assert_eq!(
        report["gate_outcomes"]["health-min-severity"]["threshold_label"],
        "critical"
    );
}

#[test]
fn shallow_directories() {
    health(
        &["--shallow-directories"],
        json!({"shallow_directories":true}),
    );
}

#[test]
fn type_coupling() {
    health(
        &["--type-aware", "--type-coupling"],
        json!({"type_aware":true,"type_coupling":true}),
    );
}

#[test]
fn churn_file() {
    let run = fixture();
    let file = run.root.join("churn.json");
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let events: Vec<_> = (1..=4)
        .map(|days| {
            json!({
                "path": "src/a.ts", "timestamp": now - days * 86_400,
                "author": "dev@example.com", "added": 6, "deleted": 1
            })
        })
        .collect();
    fs::write(
        &file,
        json!({"schema":"fallow-churn/v1","events":events}).to_string(),
    )
    .unwrap();
    compare(
        &run,
        &[
            "health",
            "--explain",
            "--hotspots",
            "--churn-file",
            file.to_str().unwrap(),
        ],
        "analyze",
        json!({"kind":"health","hotspots":true,"churn_file":file}),
    );
}

#[test]
fn trend() {
    let run = fixture();
    cli(&run.root, &["health", "--save-snapshot"]);
    compare(
        &run,
        &["health", "--explain", "--trend"],
        "analyze",
        json!({"kind":"health","trend":true}),
    );
}

#[test]
fn trend_from() {
    let run = fixture();
    let file = run.root.join("snapshot.json");
    let path = file.to_str().unwrap();
    cli(&run.root, &["health", "--save-snapshot", path]);
    compare(
        &run,
        &["health", "--explain", "--trend-from", path],
        "analyze",
        json!({"kind":"health","trend_from":path}),
    );
}

#[test]
fn type_aware() {
    let report = compare(
        &fixture(),
        &["dead-code", "--explain", "--type-aware"],
        "analyze",
        json!({"kind":"dead-code","type_aware":true}),
    );
    assert_eq!(report["type_aware"]["enabled"], true);
}

#[test]
fn security_gate() {
    let run = fixture();
    let report = compare(
        &run,
        &[
            "security",
            "--candidates",
            "--gate",
            "new",
            "--changed-since",
            &run.base,
        ],
        "security",
        json!({"candidates":true,"gate":"new","changed_since":run.base}),
    );
    assert_eq!(report["gate_outcomes"]["security"]["status"], "pass");
}

#[test]
fn architecture_group_by() {
    compare(
        &fixture(),
        &["architecture", "--explain", "--group-by", "directory"],
        "analyze",
        json!({"kind":"architecture","group_by":"directory"}),
    );
}

#[test]
fn audit_group_by() {
    let run = fixture();
    compare(
        &run,
        &[
            "audit",
            "--explain",
            "--base",
            &run.base,
            "--group-by",
            "directory",
        ],
        "audit",
        json!({"base":run.base,"group_by":"directory"}),
    );
}

#[test]
fn changed_files_baseline() {
    let run = fixture();
    let path = run.root.join("saved.json");
    let file = path.to_str().unwrap();
    cli(&run.root, &["dead-code", "--save-baseline", file]);
    compare(
        &run,
        &[
            "dead-code",
            "--explain",
            "--changed-since",
            &run.base,
            "--baseline",
            file,
        ],
        "analyze",
        json!({"kind":"dead-code","changed_since":run.base,"baseline":file}),
    );
}

#[test]
fn health_group_by() {
    health(
        &["--group-by", "directory"],
        json!({"group_by":"directory"}),
    );
}

#[test]
fn health_group() {
    health(
        &["--group-by", "directory", "--group", "src"],
        json!({"group_by":"directory","group":"src"}),
    );
}

#[test]
fn health_summary() {
    compare(
        &fixture(),
        &["health", "--explain", "--summary"],
        "analyze",
        json!({"kind":"health","summary":true}),
    );
}

#[test]
fn duplication_group_by() {
    compare(
        &fixture(),
        &["duplication", "--explain", "--group-by", "directory"],
        "analyze",
        json!({"kind":"duplication","group_by":"directory","include_fragments":true}),
    );
}

#[test]
fn configured_type_aware() {
    let run = fixture();
    fs::write(
        run.root.join(".fallowrc.json"),
        r#"{"typeAware":{"enabled":true}}"#,
    )
    .unwrap();
    let report = compare(
        &run,
        &["dead-code", "--explain"],
        "analyze",
        json!({"kind":"dead-code"}),
    );
    assert_eq!(report["type_aware"]["enabled"], true);
}

#[test]
fn report_only() {
    let report = compare(
        &fixture(),
        &[
            "duplication",
            "--explain",
            "--threshold",
            "0.1",
            "--report-only",
        ],
        "analyze",
        json!({"kind":"duplication","threshold":0.1,"include_fragments":true,"report_only":true}),
    );
    let gate = &report["gate_outcomes"]["duplication-threshold"];
    assert_eq!(gate["status"], "fail");
    assert_eq!(gate["enforced"], false);
    assert_eq!(report["exit_code"], 0);
}

#[test]
fn advisory_findings_keep_the_failed_verdict_across_surfaces() {
    let run = fixture();
    fs::write(
        run.root.join(".fallowrc.json"),
        r#"{"rules":{"security-sinks":"error","high-cyclomatic-complexity":"error"}}"#,
    )
    .unwrap();
    fs::write(
        run.root.join("src/index.ts"),
        "import { compute } from './a'; import { b } from './b'; export const a = () => b(); console.log(compute(5));\n",
    )
    .unwrap();
    fs::write(
        run.root.join("src/b.ts"),
        "import { a } from './index'; export const b = () => a; export function run(code: string) { return eval(code); }\n",
    )
    .unwrap();
    let explicit = compare(
        &run,
        &[
            "health",
            "--explain",
            "--no-findings-gate",
            "--min-severity",
            "high",
        ],
        "analyze",
        json!({"kind":"health","findings_gate":false,"min_severity":"high"}),
    );
    failed(&explicit, "health-min-severity");

    for (args, tool, mut params, gate) in [
        (
            &["health", "--explain"][..],
            "analyze",
            json!({"kind":"health"}),
            "health-findings",
        ),
        (
            &["architecture", "--explain"],
            "analyze",
            json!({"kind":"architecture"}),
            "error-severity-findings",
        ),
        (
            &["audit", "--explain", "--base", run.base.as_str()],
            "audit",
            json!({"base":run.base}),
            "audit-verdict",
        ),
        (
            &["security", "--candidates"],
            "security",
            json!({"candidates":true}),
            "security-advisory",
        ),
    ] {
        failed(&cli(&run.root, args), gate);
        let args = [args, &["--no-findings-gate"]].concat();
        params["findings_gate"] = json!(false);
        let report = compare(&run, &args, tool, params);
        assert_eq!(report["exit_code"], 0, "{gate}");
        let outcome = &report["gate_outcomes"][gate];
        assert_eq!(outcome["status"], "fail", "{gate}");
        assert_eq!(outcome["enforced"], false, "{gate}");
        let human = super::surfaces::command(&crate::fallow_binary(), super::env())
            .current_dir(&run.root)
            .args(&args)
            .args(["--format", "human", "--quiet"])
            .output()
            .unwrap();
        assert_eq!(human.status.code(), Some(0), "{args:?}: {human:?}");
    }
}

#[test]
fn duplication_severity_and_gate_policy() {
    let run = fixture();
    for (base, path_level, expected) in [
        ("warn", None, "warn"),
        ("error", None, "error"),
        ("off", None, "off"),
        ("warn", Some("error"), "error"),
        ("error", Some("off"), "error"),
        ("off", Some("warn"), "warn"),
    ] {
        let mut config = json!({"rules":{"code-duplication":base},"duplication":{"threshold":100}});
        if let Some(level) = path_level {
            config["overrides"] =
                json!([{"files":["src/b.ts"],"rules":{"code-duplication":level}}]);
        }
        fs::write(run.root.join(".fallowrc.json"), config.to_string()).unwrap();
        for (flag, options) in [
            ("", json!({})),
            ("--fail-on-findings", json!({"fail_on_findings":true})),
            ("--no-findings-gate", json!({"findings_gate":false})),
            ("--report-only", json!({"report_only":true})),
        ] {
            let mut args = vec!["duplication", "--explain"];
            if !flag.is_empty() {
                args.push(flag);
            }
            let mut params = json!({"kind":"duplication","include_fragments":true});
            params
                .as_object_mut()
                .unwrap()
                .extend(options.as_object().unwrap().clone());
            let report = compare(&run, &args, "analyze", params);
            let gates = &report["gate_outcomes"];
            let findings = report["findings"].as_array().unwrap();
            let notes = report["workspace_diagnostics"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|note| note["kind"] == "duplication-threshold-skipped")
                .count();
            assert_eq!(notes, usize::from(expected == "off"));
            if expected == "off" {
                assert!(findings.is_empty());
                for gate in ["duplication-findings", "duplication-threshold"] {
                    assert_eq!(gates[gate], json!({"status":"skipped","enforced":false}));
                }
                continue;
            }
            let error = expected == "error" || flag == "--fail-on-findings";
            let enforced = !matches!(flag, "--report-only" | "--no-findings-gate");
            assert_eq!(findings.len(), 1);
            assert_eq!(
                findings[0]["severity"],
                if error { "error" } else { "warn" }
            );
            assert_eq!(
                gates["duplication-findings"],
                json!({
                    "status": if error {"fail"} else {"pass"},
                    "observed": if error {1.0} else {0.0},
                    "threshold": 0.0, "threshold_label":"error", "enforced":enforced
                })
            );
            assert_eq!(
                gates["duplication-threshold"]["enforced"],
                flag != "--report-only"
            );
            assert_eq!(report["exit_code"], u8::from(error && enforced));
        }
    }
}
