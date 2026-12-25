use serde_json::{Value, json};

use super::{cli, compare, fixture};

fn audit(args: &[&str], mut params: Value) -> Value {
    let run = fixture();
    params["base"] = json!(run.base);
    compare(
        &run,
        &[&["audit", "--explain", "--base", &run.base][..], args].concat(),
        "audit",
        params,
    )
}

fn inherited_finding(gate: &str) -> Value {
    let run = fixture();
    std::fs::write(
        run.root.join(".fallowrc.json"),
        r#"{"rules":{"unused-file":"error"}}"#,
    )
    .unwrap();
    for args in [
        &["add", ".fallowrc.json"][..],
        &[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.test",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-q",
            "-m",
            "enable unused-file error",
        ][..],
    ] {
        let status = std::process::Command::new("git")
            .current_dir(&run.root)
            .args(args)
            .status()
            .unwrap();
        assert!(status.success(), "git {args:?} failed");
    }
    // A blank line changes the file but keeps the unused file finding from HEAD.
    std::fs::write(run.root.join("src/tiny.ts"), "export const tiny = 1;\n\n").unwrap();
    let report = compare(
        &run,
        &["audit", "--explain", "--base", "HEAD", "--gate", gate],
        "audit",
        json!({"base":"HEAD", "gate":gate}),
    );
    assert_eq!(report["attribution"]["gate"], gate);
    assert_eq!(report["dead_code"]["findings"].as_array().unwrap().len(), 1);
    assert_eq!(report["gate_outcomes"]["audit-verdict"]["enforced"], true);
    report
}

#[test]
fn brief() {
    let report = audit(&["--brief"], json!({"kind":"brief"}));
    assert_eq!(report["kind"], "audit-brief");
    assert_eq!(report["exit_code"], 0);
}

#[test]
fn gate_new_only() {
    let report = inherited_finding("new-only");
    assert_eq!(report["attribution"]["dead_code_inherited"], 1);
    assert_eq!(report["gate_outcomes"]["audit-verdict"]["status"], "pass");
    assert_eq!(report["exit_code"], 0);
}

#[test]
fn gate_all() {
    let report = inherited_finding("all");
    assert_eq!(report["gate_outcomes"]["audit-verdict"]["status"], "fail");
    assert_eq!(report["exit_code"], 1);
}

#[test]
fn worsened() {
    let report = audit(&["--worsened", "error"], json!({"worsened":"error"}));
    assert_eq!(report["attribution"]["worsened"], "error");
}

#[test]
fn introduced_clones_use_the_audit_rule_even_when_duplication_is_off() {
    let run = fixture();
    for config in [
        json!({"rules":{"code-duplication":"off","introduced-clone-group":"error"}}),
        json!({
            "rules":{"introduced-clone-group":"error"},
            "overrides":[{"files":["src/b.ts"],"rules":{"code-duplication":"off"}}]
        }),
    ] {
        std::fs::write(run.root.join(".fallowrc.json"), config.to_string()).unwrap();
        let report = compare(
            &run,
            &[
                "audit",
                "--explain",
                "--base",
                &run.base,
                "--only-analyses",
                "duplication",
            ],
            "audit",
            json!({"base":run.base, "only_analyses":["duplication"]}),
        );
        assert_eq!(report["exit_code"], 1);
        assert_eq!(report["gate_outcomes"]["audit-verdict"]["status"], "fail");
        assert_eq!(report["attribution"]["duplication_introduced"], 1);
        let finding = &report["duplication"]["findings"][0];
        assert_eq!(finding["details"]["introduced"], true);
        assert_eq!(finding["severity"], "error");
    }
}

#[test]
fn only_analyses() {
    audit(
        &["--only-analyses", "health"],
        json!({"only_analyses":["health"]}),
    );
}

#[test]
fn skip_analyses() {
    audit(
        &["--skip-analyses", "health"],
        json!({"skip_analyses":["health"]}),
    );
}

#[test]
fn type_aware() {
    audit(&["--type-aware"], json!({"type_aware":true}));
}

#[test]
fn explain_skipped() {
    audit(&["--explain-skipped"], json!({"explain_skipped":true}));
}

fn baseline(command: &str, flag: &str, key: &str) {
    let run = fixture();
    let path = run.root.join("baseline.json");
    let file = path.to_str().unwrap();
    cli(&run.root, &[command, "--save-baseline", file]);
    compare(
        &run,
        &["audit", "--explain", "--base", &run.base, flag, file],
        "audit",
        json!({"base":run.base, (key):file}),
    );
}

#[test]
fn dead_code_baseline() {
    baseline("dead-code", "--dead-code-baseline", "dead_code_baseline");
}

#[test]
fn health_baseline() {
    baseline("health", "--health-baseline", "health_baseline");
}

#[test]
fn duplication_baseline() {
    baseline(
        "duplication",
        "--duplication-baseline",
        "duplication_baseline",
    );
}

#[test]
fn brief_without_changes() {
    let run = fixture();
    let report = compare(
        &run,
        &["audit", "--explain", "--brief", "--base", "HEAD"],
        "audit",
        json!({"base":"HEAD","kind":"brief"}),
    );
    assert_eq!(report["changed_files_count"], 0);
}

#[test]
fn brief_gate_all() {
    let report = audit(
        &["--brief", "--gate", "all"],
        json!({"kind":"brief","gate":"all"}),
    );
    assert_eq!(report["attribution"]["gate"], "all");
}

/// Each surface rejects a selection of analyses on the brief.
#[test]
fn brief_keeps_all_configured_sections() {
    let report = audit(&["--brief"], json!({"kind":"brief"}));
    for section in ["dead_code", "health", "duplication"] {
        assert!(report[section].is_object(), "{section}");
    }
}

#[test]
fn counted_warning_uses_the_audit_findings_gate() {
    for (flag, params, configured, verdict, enforced, code) in [
        (None, json!({}), false, "warn", true, 0),
        (
            Some("--fail-on-findings"),
            json!({"fail_on_findings":true}),
            false,
            "fail",
            true,
            1,
        ),
        (None, json!({}), true, "fail", true, 1),
        (
            Some("--no-findings-gate"),
            json!({"findings_gate":false}),
            false,
            "warn",
            false,
            0,
        ),
        (
            Some("--no-findings-gate"),
            json!({"findings_gate":false}),
            true,
            "fail",
            false,
            0,
        ),
        (
            Some("--no-fail-on-findings"),
            json!({"fail_on_findings":false}),
            true,
            "warn",
            true,
            0,
        ),
    ] {
        let run = fixture();
        let mut config = json!({"rules":{"unused-file":"warn"}});
        if configured {
            config["audit"] = json!({"failOnFindings":true});
        }
        std::fs::write(run.root.join(".fallowrc.json"), config.to_string()).unwrap();
        std::fs::write(run.root.join("src/new.ts"), "export const extra = 1;\n").unwrap();
        let mut args = vec!["audit", "--explain", "--base", "HEAD"];
        args.extend(flag);
        let mut params = params;
        params["base"] = json!("HEAD");
        let report = compare(&run, &args, "audit", params);
        assert_eq!(report["attribution"]["dead_code_introduced"], 1, "{report}");
        assert_eq!(report["dead_code"]["findings"][0]["severity"], "warn");
        assert_eq!(report["verdict"], verdict, "{args:?}");
        let gate = &report["gate_outcomes"]["audit-verdict"];
        assert_eq!(gate["status"], verdict);
        assert_eq!(gate["enforced"], enforced);
        assert_eq!(report["exit_code"], code);
    }
}

#[test]
fn invalid_comments_follow_the_audit_gate_on_every_surface() {
    for (rule, section, comment) in [
        (
            "invalid-suppression-marker",
            "duplication",
            "// fallow-ignore-start unused-export",
        ),
        (
            "invalid-threshold-override",
            "health",
            "// fallow-override-threshold-next-line maxCognitive=no -- parser",
        ),
    ] {
        for (severity, override_level, edit, gate, promote, verdict) in [
            ("error", None, "token", "new-only", false, "fail"),
            ("error", None, "shift", "new-only", false, "pass"),
            ("error", None, "shift", "all", false, "fail"),
            ("error", Some("warn"), "token", "new-only", false, "warn"),
            ("warn", None, "token", "new-only", true, "fail"),
            ("warn", None, "shift", "new-only", true, "pass"),
            ("warn", None, "copy", "new-only", true, "fail"),
            ("off", None, "token", "all", true, "pass"),
            ("error", Some("off"), "token", "new-only", true, "pass"),
            ("off", Some("error"), "token", "new-only", false, "fail"),
        ] {
            let mut project = super::Project::default();
            let mut config = json!({"rules":{(rule):severity,"added-suppression":"off"}});
            if let Some(level) = override_level {
                config["overrides"] = json!([{"files":["src/**"],"rules":{(rule):level}}]);
            }
            project.file(".fallowrc.json", config.to_string());
            project.file(
                "package.json",
                r#"{"name":"comments","main":"src/index.ts"}"#,
            );
            let source = format!("{comment}\nexport const f = () => 1;\n");
            project.file("src/index.ts", &source);
            let run = super::materialize(&project);
            let head = match edit {
                "token" => source
                    .replace("unused-export", "unused-type")
                    .replace("=no", "=bad"),
                "shift" => format!("\n{source}"),
                "copy" => format!("{source}{comment}\nexport const g = () => 2;\n"),
                _ => unreachable!(),
            };
            std::fs::write(run.root.join("src/index.ts"), head).unwrap();
            let mut args = vec!["audit", "--explain", "--base", "HEAD", "--gate", gate];
            if promote {
                args.push("--fail-on-findings");
            }
            let report = compare(
                &run,
                &args,
                "audit",
                json!({
                    "base":"HEAD", "gate":gate, "fail_on_findings":promote,
                }),
            );
            assert_eq!(
                report["verdict"], verdict,
                "{rule} {config} {args:?} {report}"
            );
            assert_eq!(report["gate_outcomes"]["audit-verdict"]["status"], verdict);
            assert_eq!(report["exit_code"], i32::from(verdict == "fail"));
            let level = override_level.unwrap_or(severity);
            let rows = report[section]["findings"].as_array().unwrap();
            let total = if level == "off" {
                0
            } else if edit == "copy" {
                2
            } else {
                1
            };
            assert_eq!(rows.len(), total, "{report}");
            let compared = gate == "new-only";
            let introduced = usize::from(compared && total > 0 && edit != "shift");
            let inherited = if compared { total - introduced } else { 0 };
            let prefix = rule.replace('-', "_");
            assert_eq!(report["summary"][format!("{prefix}_findings")], total);
            assert_eq!(
                report["attribution"][format!("{prefix}_introduced")],
                introduced
            );
            assert_eq!(
                report["attribution"][format!("{prefix}_inherited")],
                inherited
            );
            for (index, row) in rows.iter().enumerate() {
                assert_eq!(row["rule"], rule);
                assert_eq!(row["severity"], level);
                assert_eq!(
                    row["details"]["introduced"].as_bool(),
                    compared.then_some(index >= inherited)
                );
            }
        }
    }
}
